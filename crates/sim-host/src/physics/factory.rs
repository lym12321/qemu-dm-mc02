//! Compiled native worlds. The world is the only native
//! reset/step/close owner; bound motors retain commands and CAN feedback.

use super::{ImuSample, JointState};
use sim_core::{PortCategory, PortSpec};

#[derive(Clone, Debug, PartialEq)]
pub struct PhysicsState {
    pub native_time_s: f64,
    pub joints: Vec<(String, JointState)>,
    pub imus: Vec<(String, ImuSample)>,
}

#[cfg(any(feature = "mujoco", feature = "gazebo"))]
use super::binding::JointDriveBinding;
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
use crate::runtime::{HostContext, HostEvent, HostInput, HostOptions, HostRegistry};
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
use sim_core::Direction;
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
use sim_core::{
    BuildContext, Capability, Component, Error, Factory, Failure, NodeDescription, NodeSpec,
    Result, Session, StepContext, StepResult, Stepper, Topology,
};
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
use std::cell::RefCell;
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
use std::{collections::BTreeSet, rc::Rc, sync::Arc};

#[cfg(any(feature = "mujoco", feature = "gazebo"))]
fn admission(message: &str) -> Failure {
    Arc::new(Error::Admission(message.into()))
}
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
fn state_error(message: &str) -> Failure {
    Arc::new(Error::State(message.into()))
}

fn binding_port(name: &str, protocol: &str) -> PortSpec {
    let mut port = PortSpec::new(name, protocol);
    port.category = PortCategory::Binding;
    port
}

const JOINT_PREFIX: &str = "joint:";

/// Declare the joint before acquiring the world. Attach a JointDriveBinding
/// for the same joint when creating the driver.
pub fn joint_drive_port(name: &str, joint: &str) -> PortSpec {
    let mut port = binding_port(name, "joint-drive");
    port.min_connections = 1;
    port.capabilities.insert(format!("{JOINT_PREFIX}{joint}"));
    port
}

#[cfg(any(feature = "mujoco", feature = "gazebo"))]
fn declared_joint(port: &PortSpec) -> Result<&str> {
    let mut names = port
        .capabilities
        .iter()
        .filter_map(|c| c.strip_prefix(JOINT_PREFIX));
    match (names.next(), names.next()) {
        (Some(name), None) if !name.is_empty() => Ok(name),
        _ => Err(admission("world drives require one declared joint")),
    }
}

#[cfg(any(feature = "mujoco", feature = "gazebo"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorldControl {
    Direct,
    Bound,
}

#[cfg(feature = "mujoco")]
#[derive(Clone, Debug)]
pub struct MujocoOptions {
    pub model: std::path::PathBuf,
    pub bindings: super::mujoco::MujocoBindings,
    pub control: WorldControl,
}
#[cfg(feature = "mujoco")]
impl MujocoOptions {
    pub fn validate(&self) -> Result<()> {
        self.bindings.validate()?;
        for (alias, _, _) in &self.bindings.imus {
            if alias.contains('.') {
                return Err(admission(
                    "world IMU aliases require a single port identifier",
                ));
            }
            sim_core::Endpoint::new("world", format!("imu.{alias}"))?;
        }
        if self.model.as_os_str().is_empty()
            || self.model.to_str().is_none_or(|path| path.contains('\0'))
            || !self.model.is_file()
            || self.bindings.joints.is_empty() && self.bindings.imus.is_empty()
            || self.control == WorldControl::Bound && self.bindings.joints.is_empty()
        {
            return Err(admission("MuJoCo requires a model file and joint/IMU bindings; bound control requires joints"));
        }
        Ok(())
    }
}

#[cfg(feature = "gazebo")]
#[derive(Clone, Debug)]
pub struct GazeboOptions {
    pub model: std::path::PathBuf,
    pub bindings: super::gazebo::GazeboBindings,
    pub resource_paths: Vec<std::path::PathBuf>,
    pub control: WorldControl,
}
#[cfg(feature = "gazebo")]
impl GazeboOptions {
    pub fn validate(&self) -> Result<()> {
        self.bindings.validate()?;
        for (alias, _, _, _) in &self.bindings.imus {
            if alias.contains('.') {
                return Err(admission(
                    "world IMU aliases require a single port identifier",
                ));
            }
            sim_core::Endpoint::new("world", format!("imu.{alias}"))?;
        }
        if self.model.as_os_str().is_empty()
            || self.model.to_str().is_none_or(|path| path.contains('\0'))
            || !self.model.is_file()
            || self.control == WorldControl::Bound && self.bindings.joints.is_empty()
        {
            return Err(admission(
                "Gazebo requires a model file; bound control requires joints",
            ));
        }
        super::gazebo::resource_directories(&self.resource_paths)?;
        Ok(())
    }
}

#[cfg(any(feature = "mujoco", feature = "gazebo"))]
enum NativeOptions<'a> {
    #[cfg(feature = "mujoco")]
    Mujoco(&'a MujocoOptions),
    #[cfg(feature = "gazebo")]
    Gazebo(&'a GazeboOptions),
}
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
impl<'a> NativeOptions<'a> {
    fn from_node(node: &'a NodeSpec<HostOptions>) -> Result<Self> {
        match (node.kind.as_str(), &node.options) {
            #[cfg(feature = "mujoco")]
            ("physics.mujoco", HostOptions::Mujoco(options)) => Ok(Self::Mujoco(options)),
            #[cfg(feature = "gazebo")]
            ("physics.gazebo", HostOptions::Gazebo(options)) => Ok(Self::Gazebo(options)),
            _ => Err(admission(
                "native world requires options matching its backend kind",
            )),
        }
    }
    fn validate(&self) -> Result<()> {
        match self {
            #[cfg(feature = "mujoco")]
            Self::Mujoco(options) => options.validate(),
            #[cfg(feature = "gazebo")]
            Self::Gazebo(options) => options.validate(),
        }
    }
    fn control(&self) -> WorldControl {
        match self {
            #[cfg(feature = "mujoco")]
            Self::Mujoco(options) => options.control,
            #[cfg(feature = "gazebo")]
            Self::Gazebo(options) => options.control,
        }
    }
    fn joint_names(&self) -> Vec<String> {
        match self {
            #[cfg(feature = "mujoco")]
            Self::Mujoco(options) => options
                .bindings
                .joints
                .iter()
                .map(|(name, _)| name.clone())
                .collect(),
            #[cfg(feature = "gazebo")]
            Self::Gazebo(options) => options
                .bindings
                .joints
                .iter()
                .map(|(name, _, _)| name.clone())
                .collect(),
        }
    }
    fn imu_names(&self) -> Vec<String> {
        match self {
            #[cfg(feature = "mujoco")]
            Self::Mujoco(options) => options
                .bindings
                .imus
                .iter()
                .map(|(name, _, _)| name.clone())
                .collect(),
            #[cfg(feature = "gazebo")]
            Self::Gazebo(options) => options
                .bindings
                .imus
                .iter()
                .map(|(name, _, _, _)| name.clone())
                .collect(),
        }
    }
    fn acquire(&self) -> Result<Box<dyn NativePhysics>> {
        match self {
            #[cfg(feature = "mujoco")]
            Self::Mujoco(options) => Ok(Box::new(super::mujoco::MujocoPhysics::from_xml_path(
                &options.model,
                options.bindings.clone(),
            )?)),
            #[cfg(feature = "gazebo")]
            Self::Gazebo(options) => Ok(Box::new(super::gazebo::GazeboPhysics::from_sdf_path(
                &options.model,
                options.bindings.clone(),
                &options.resource_paths,
            )?)),
        }
    }
}

#[cfg(any(feature = "mujoco", feature = "gazebo"))]
use super::{joints::JointExecution, participant::PhysicsParticipant, JointPhysics, NativePhysics};
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
enum WorldExecution {
    Unbound(Box<dyn NativePhysics>),
    Direct(PhysicsParticipant<Box<dyn NativePhysics>>),
    Bound(JointExecution<Box<dyn NativePhysics>>),
    Closed,
}
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
struct WorldState {
    execution: WorldExecution,
    completed_cut: Option<u64>,
}
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
pub struct NativeWorld {
    state: Rc<RefCell<WorldState>>,
    context: HostContext,
    joint_names: Vec<String>,
    imu_names: Vec<String>,
    bound: bool,
    bindings: Vec<JointDriveBinding>,
}
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
impl WorldState {
    fn physics(&self) -> Result<&dyn NativePhysics> {
        match &self.execution {
            WorldExecution::Unbound(physics) => Ok(physics.as_ref()),
            WorldExecution::Direct(owner) => Ok(owner.physics().as_ref()),
            WorldExecution::Bound(owner) => Ok(owner.physics().as_ref()),
            WorldExecution::Closed => Err(state_error("native world is closed")),
        }
    }
    fn completed(&self) -> Result<u64> {
        let cut = self
            .completed_cut
            .ok_or_else(|| state_error("world reads require a completed healthy cut"))?;
        match &self.execution {
            WorldExecution::Direct(owner) => owner.check_live()?,
            WorldExecution::Bound(owner) => owner.check_live()?,
            _ => return Err(state_error("world requires an initialized executor")),
        }
        Ok(cut)
    }
}
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
impl NativeWorld {
    fn with_completed<T>(
        &self,
        operation: impl FnOnce(&dyn NativePhysics, u64) -> Result<T>,
    ) -> Result<T> {
        self.context.check_io()?;
        let result = (|| {
            let state = self
                .state
                .try_borrow()
                .map_err(|_| state_error("native world reads require completed execution"))?;
            operation(state.physics()?, state.completed()?)
        })();
        result.map_err(|error| {
            if matches!(error.downcast_ref::<Error>(), Some(Error::Admission(_))) {
                error
            } else {
                self.context.fail(error)
            }
        })
    }
    pub fn time_s(&self) -> Result<f64> {
        self.with_completed(|physics, _| physics.time_s())
    }
    pub fn get_joint_state(&self, name: &str) -> Result<JointState> {
        self.with_completed(|physics, _| physics.get_joint_state(name))
    }
    pub fn get_body_pose(&self, name: &str) -> Result<super::BodyPose> {
        self.with_completed(|physics, _| physics.get_body_pose(name))
    }
    pub fn get_imu(&self, name: &str) -> Result<ImuSample> {
        self.with_completed(|physics, _| physics.get_imu(name))
    }
}
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
impl sim_core::ConnectionOwner<HostInput, HostEvent> for NativeWorld {
    fn attach_port(
        &mut self,
        attachment: sim_core::Attachment<HostInput, HostEvent>,
    ) -> Result<Box<dyn std::any::Any>> {
        if !self.bound
            || !matches!(self.state.borrow().execution, WorldExecution::Unbound(_))
            || attachment.owner_port != "drives"
            || attachment.descriptor.category != PortCategory::Binding
            || attachment.descriptor.protocol != "joint-drive"
            || attachment.descriptor.direction != Direction::InOut
        {
            return Err(admission(
                "world requires an uninitialized joint-drive binding",
            ));
        }
        let binding = attachment
            .endpoint
            .downcast::<JointDriveBinding>()
            .map_err(|_| admission("world requires a typed JointDriveBinding"))?;
        if declared_joint(&attachment.descriptor)? != binding.joint
            || !self.joint_names.contains(&binding.joint)
            || self.bindings.iter().any(|previous| {
                previous.joint == binding.joint || Rc::ptr_eq(&previous.driver, &binding.driver)
            })
        {
            return Err(admission(
                "world joints and drivers require distinct declared bindings",
            ));
        }
        self.bindings.push(*binding);
        Ok(Box::new(()))
    }
}
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
impl Stepper<HostInput, HostEvent> for NativeWorld {
    fn preflight_step(&mut self, step: &StepContext, _: &HostContext) -> Result<()> {
        let mut state = self.state.borrow_mut();
        state.completed_cut = None;
        match &mut state.execution {
            WorldExecution::Direct(owner) => owner.preflight_step(*step),
            WorldExecution::Bound(owner) => owner.preflight_step(*step),
            _ => Err(state_error("world requires an initialized executor")),
        }
    }
    fn step(&mut self, step: &StepContext, _: &HostContext) -> Result<StepResult<HostEvent>> {
        let mut state = self.state.borrow_mut();
        match &mut state.execution {
            WorldExecution::Direct(owner) => {
                owner.step(*step)?;
            }
            WorldExecution::Bound(owner) => {
                owner.step(*step)?;
            }
            _ => return Err(state_error("world requires an initialized executor")),
        }
        state.completed_cut = Some(step.t_sim_ns);
        Ok(StepResult::reached(step.t_sim_ns))
    }
}
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
fn efforts(names: &[String], values: &[(String, f64)]) -> Result<()> {
    let mut seen = BTreeSet::new();
    if values.is_empty()
        || values
            .iter()
            .any(|(name, value)| !names.contains(name) || !value.is_finite() || !seen.insert(name))
    {
        return Err(admission(
            "joint effort requires distinct bound joints and finite torque values",
        ));
    }
    Ok(())
}
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
impl sim_core::Input<HostInput, HostEvent> for NativeWorld {
    fn input(&mut self, port: &str, input: HostInput, _: &HostContext) -> Result<()> {
        if self.bound || port != "effort" {
            return Err(admission("world cannot accept effort input"));
        }
        let HostInput::JointEffort(values) = input else {
            return Err(admission("world effort requires joint torque values"));
        };
        efforts(&self.joint_names, &values)?;
        let mut state = self.state.borrow_mut();
        let WorldExecution::Direct(owner) = &mut state.execution else {
            return Err(state_error("world requires direct executor"));
        };
        for (name, effort) in &values {
            owner.physics().validate_joint_effort(name, *effort)?;
        }
        for (name, effort) in values {
            owner.physics_mut().set_joint_effort(&name, effort)?;
        }
        Ok(())
    }
}
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
impl sim_core::Sampler<HostInput, HostEvent> for NativeWorld {
    fn sample(&mut self, cut: u64, context: &HostContext) -> Result<()> {
        let state = self.with_completed(|physics, completed| {
            if completed != cut {
                return Err(state_error("world sample requires its completed cut"));
            }
            Ok(PhysicsState {
                native_time_s: physics.time_s()?,
                joints: self
                    .joint_names
                    .iter()
                    .map(|name| Ok((name.clone(), physics.get_joint_state(name)?)))
                    .collect::<Result<_>>()?,
                imus: self
                    .imu_names
                    .iter()
                    .map(|name| Ok((name.clone(), physics.get_imu(name)?)))
                    .collect::<Result<_>>()?,
            })
        })?;
        for (_, sample) in &state.imus {
            sample.validate()?;
        }
        context.emit(
            Some("state"),
            "physics.state",
            HostEvent::PhysicsState(state),
            sim_core::EventTime {
                mapped_time_ns: Some(cut),
                delivery_time_ns: Some(cut),
                quality: Some(sim_core::TimeQuality::Sampled),
                ..Default::default()
            },
        )?;
        Ok(())
    }
}
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
impl Component<HostInput, HostEvent> for NativeWorld {
    fn close(&mut self) -> Result<()> {
        let mut state = self.state.borrow_mut();
        state.completed_cut = None;
        match std::mem::replace(&mut state.execution, WorldExecution::Closed) {
            WorldExecution::Unbound(mut physics) => physics.close(),
            WorldExecution::Direct(mut owner) => owner.close(),
            WorldExecution::Bound(mut owner) => owner.close(),
            WorldExecution::Closed => Ok(()),
        }
    }
    fn reset(&mut self, session: Session, _: &HostContext) -> Result<()> {
        let mut state = self.state.borrow_mut();
        state.completed_cut = None;
        state.execution = match std::mem::replace(&mut state.execution, WorldExecution::Closed) {
            WorldExecution::Unbound(physics) => {
                if self.bound {
                    WorldExecution::Bound(JointExecution::new(physics, self.bindings.clone())?)
                } else {
                    WorldExecution::Direct(PhysicsParticipant::new(physics)?)
                }
            }
            existing => existing,
        };
        match &mut state.execution {
            WorldExecution::Direct(owner) => owner.reset(session)?,
            WorldExecution::Bound(owner) => owner.reset(session)?,
            _ => return Err(state_error("world executor is unavailable during reset")),
        }
        state.completed_cut = Some(session.t_sim_ns);
        Ok(())
    }
    fn stepper(&mut self) -> Option<&mut dyn Stepper<HostInput, HostEvent>> {
        Some(self)
    }
    fn sampler(&mut self) -> Option<&mut dyn sim_core::Sampler<HostInput, HostEvent>> {
        Some(self)
    }
    fn input(&mut self) -> Option<&mut dyn sim_core::Input<HostInput, HostEvent>> {
        (!self.bound && !self.joint_names.is_empty()).then_some(self)
    }
    fn connection_owner(
        &mut self,
    ) -> Option<&mut dyn sim_core::ConnectionOwner<HostInput, HostEvent>> {
        self.bound.then_some(self)
    }
}

#[cfg(any(feature = "mujoco", feature = "gazebo"))]
pub struct NativeFactory;
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
impl sim_core::InputValidator<HostOptions, HostInput> for NativeFactory {
    fn validate_input(
        &self,
        node: &NodeSpec<HostOptions>,
        port: &str,
        value: HostInput,
        connected: &[String],
    ) -> Result<HostInput> {
        let options = NativeOptions::from_node(node)?;
        let HostInput::JointEffort(values) = &value else {
            return Err(admission("world effort requires joint torque values"));
        };
        if options.control() != WorldControl::Direct
            || port != "effort"
            || connected.iter().any(|name| name == port)
        {
            return Err(admission("world requires unconnected direct effort input"));
        }
        efforts(&options.joint_names(), values)?;
        Ok(value)
    }
}
#[cfg(any(feature = "mujoco", feature = "gazebo"))]
impl Factory<HostOptions, HostInput, HostEvent> for NativeFactory {
    fn describe(&self, node: &NodeSpec<HostOptions>) -> Result<NodeDescription> {
        let options = NativeOptions::from_node(node)?;
        options.validate()?;
        let mut state = binding_port("state", "joint-state");
        state.direction = Direction::Out;
        let mut ports = vec![state];
        for alias in options.imu_names() {
            let mut imu = PortSpec::new(format!("imu.{alias}"), "imu");
            imu.category = PortCategory::Signal;
            imu.direction = Direction::Out;
            ports.push(imu);
        }
        let mut capabilities = vec![Capability::Step, Capability::Sample];
        if options.control() == WorldControl::Bound {
            let mut drives = binding_port("drives", "joint-drive");
            drives.min_connections = 1;
            drives.max_connections = None;
            ports.push(drives);
            capabilities.push(Capability::BindingOwner);
        } else if !options.joint_names().is_empty() {
            let mut effort = binding_port("effort", "joint-effort");
            effort.direction = Direction::In;
            effort.capabilities.insert("external_input".into());
            ports.push(effort);
            capabilities.push(Capability::Input);
        }
        Ok(NodeDescription::new(ports, capabilities))
    }
    fn create(
        &self,
        node: &NodeSpec<HostOptions>,
        build: &mut BuildContext<'_, HostOptions, HostInput, HostEvent>,
    ) -> Result<Box<dyn Component<HostInput, HostEvent>>> {
        let options = NativeOptions::from_node(node)?;
        let physics = options.acquire()?;
        let world = NativeWorld {
            state: Rc::new(RefCell::new(WorldState {
                execution: WorldExecution::Unbound(physics),
                completed_cut: None,
            })),
            context: build.context(),
            joint_names: options.joint_names(),
            imu_names: options.imu_names(),
            bound: options.control() == WorldControl::Bound,
            bindings: vec![],
        };
        for alias in &world.imu_names {
            let port = format!("imu.{alias}");
            if build.peers(&port)?.is_empty() {
                continue;
            }
            let state = Rc::downgrade(&world.state);
            let context = world.context.clone();
            let alias = alias.clone();
            build.attach::<_, ()>(
                &port,
                crate::fabric::imu::ImuAttachment::Source(Rc::new(move || {
                    context.check_io()?;
                    let result = (|| {
                        let owner = state
                            .upgrade()
                            .ok_or_else(|| state_error("native world is closed"))?;
                        let state = owner.try_borrow().map_err(|_| {
                            state_error("native world reads require completed execution")
                        })?;
                        let cut = state.completed()?;
                        Ok(crate::signals::ImuSignalSample {
                            sample: state.physics()?.get_imu(&alias)?,
                            source_time_ns: None,
                            mapped_time_ns: cut,
                        })
                    })();
                    result.map_err(|error| context.fail(error))
                })),
            )?;
        }
        Ok(Box::new(world))
    }
    fn input_validator(&self) -> Option<&dyn sim_core::InputValidator<HostOptions, HostInput>> {
        Some(self)
    }
    fn validate_topology(
        &self,
        topology: &Topology<HostOptions>,
        descriptions: &[NodeDescription],
        _: &HostRegistry,
    ) -> Result<()> {
        let mut occupied: BTreeSet<(String, String)> = BTreeSet::new();
        for link in &topology.links {
            for (endpoint, peer) in [(&link.source, &link.target), (&link.target, &link.source)] {
                let node = topology
                    .nodes
                    .iter()
                    .find(|node| node.name == endpoint.node)
                    .expect("core admitted node");
                if !matches!(node.kind.as_str(), "physics.mujoco" | "physics.gazebo") {
                    continue;
                }
                let options = NativeOptions::from_node(node)?;
                if options
                    .imu_names()
                    .iter()
                    .any(|alias| endpoint.port == format!("imu.{alias}"))
                {
                    continue;
                }
                if options.control() != WorldControl::Bound || endpoint.port != "drives" {
                    return Err(admission("world connections require bound joint drives"));
                }
                let peer_index = topology
                    .nodes
                    .iter()
                    .position(|node| node.name == peer.node)
                    .expect("core admitted peer");
                let joint = declared_joint(descriptions[peer_index].port(&peer.port)?)?;
                if !options.joint_names().iter().any(|name| name == joint)
                    || !occupied.insert((node.name.clone(), joint.to_owned()))
                {
                    return Err(admission(
                        "world joint bindings must be declared and distinct",
                    ));
                }
            }
        }
        Ok(())
    }
}

#[cfg(feature = "devices")]
pub use crate::devices::dji::factory::{M3508Factory, M3508Options, MotorPlant};
