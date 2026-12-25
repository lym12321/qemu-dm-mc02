use crate::{
    physics::{binding::JointDriveBinding, factory::joint_drive_port, rotor},
    runtime::{admission, HostContext, HostEvent, HostInput, HostOptions, HostRegistry},
};
use sim_core::{
    BuildContext, Capability, Component, Factory, NodeDescription, NodeSpec, PortSpec, Result,
    Session, StepContext, StepResult, Stepper, Topology,
};
use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

#[derive(Clone, Debug)]
pub enum MotorPlant {
    FixedRotor {
        position_rad: f64,
        velocity_rad_s: f64,
    },
    RigidRotor(rotor::RotorOptions),
    Joint {
        joint: String,
        gear_ratio: f64,
    },
}
#[derive(Clone, Debug)]
pub struct M3508Options {
    pub device: super::DeviceOptions,
    pub plant: MotorPlant,
}
impl M3508Options {
    pub fn validate(&self) -> Result<()> {
        self.device.validate()?;
        match &self.plant {
            MotorPlant::FixedRotor {
                position_rad,
                velocity_rad_s,
            } if !position_rad.is_finite() || !velocity_rad_s.is_finite() => {
                return Err(admission("fixed rotor values must be finite"))
            }
            MotorPlant::RigidRotor(options) => {
                rotor::Rotor::new(*options)?;
            }
            MotorPlant::Joint { joint, gear_ratio }
                if joint.is_empty()
                    || joint.contains('\0')
                    || !gear_ratio.is_finite()
                    || *gear_ratio <= 0.0
                    || !(20.0 * self.device.torque_per_amp * gear_ratio).is_finite() =>
            {
                return Err(admission(
                    "joint motor requires a name and finite positive gearing/maximum effort",
                ))
            }
            _ => {}
        }
        Ok(())
    }
}

enum MotorExecution {
    Fixed(f64, f64),
    Rigid(rotor::Rotor),
    Bound,
}
pub(crate) struct Motor {
    device: Rc<RefCell<super::M3508Device>>,
    execution: MotorExecution,
    connection: Rc<RefCell<crate::runtime::CanConnection>>,
}
#[cfg(feature = "worker")]
impl Motor {
    pub(crate) fn device_state(&self) -> Result<super::DeviceState> {
        Ok(self
            .device
            .try_borrow()
            .map_err(|_| crate::runtime::state_error("motor reads require completed execution"))?
            .state())
    }
}
impl Component<HostInput, HostEvent> for Motor {
    fn close(&mut self) -> Result<()> {
        self.device.borrow_mut().close();
        Ok(())
    }
    fn reset(&mut self, session: Session, _: &HostContext) -> Result<()> {
        let (position, velocity) = match &mut self.execution {
            MotorExecution::Fixed(position, velocity) => (*position, *velocity),
            MotorExecution::Rigid(rotor) => {
                rotor.reset();
                rotor.state()
            }
            MotorExecution::Bound => return Ok(()),
        };
        self.device.borrow_mut().reset(session, position, velocity)
    }
    fn stepper(&mut self) -> Option<&mut dyn Stepper<HostInput, HostEvent>> {
        (!matches!(self.execution, MotorExecution::Bound)).then_some(self)
    }
}
impl Stepper<HostInput, HostEvent> for Motor {
    fn step(&mut self, context: &StepContext, _: &HostContext) -> Result<StepResult<HostEvent>> {
        let mut device = self.device.borrow_mut();
        let plan = device.prepare_step(*context)?;
        let (position, velocity) = match &mut self.execution {
            MotorExecution::Fixed(position, velocity) => (*position, *velocity),
            MotorExecution::Rigid(rotor) => {
                let active = plan.active_until_ns() - (context.t_sim_ns - context.dt_ns);
                if active > 0 {
                    rotor.step(active as f64 / 1e9, plan.effort_nm())?;
                }
                let coast = context.t_sim_ns - plan.active_until_ns();
                if coast > 0 {
                    rotor.step(coast as f64 / 1e9, 0.0)?;
                }
                rotor.state()
            }
            MotorExecution::Bound => {
                return Err(admission("bound motors are stepped by their world"))
            }
        };
        let result = device.complete_step(&plan, position, velocity, &mut |frame| {
            self.connection.borrow_mut().send(frame)
        })?;
        Ok(StepResult {
            status: result.status,
            reached_time_ns: result.reached_time_ns,
            diagnostics: result.diagnostics.map(|state| HostEvent::M3508State {
                current_raw: state.current_raw,
                rejected_commands: state.rejected_commands,
            }),
        })
    }
}

pub struct M3508Factory;
impl Factory<HostOptions, HostInput, HostEvent> for M3508Factory {
    fn describe(&self, node: &NodeSpec<HostOptions>) -> Result<NodeDescription> {
        let HostOptions::M3508(options) = &node.options else {
            return Err(admission("device.dji-m3508 requires M3508 options"));
        };
        options.validate()?;
        let mut can = PortSpec::new("can", "can");
        can.min_connections = 1;
        if let MotorPlant::Joint { joint, .. } = &options.plant {
            let joint = joint_drive_port("joint", joint);
            Ok(NodeDescription::new(vec![can, joint], []))
        } else {
            Ok(NodeDescription::new(vec![can], [Capability::Step]))
        }
    }
    fn create(
        &self,
        node: &NodeSpec<HostOptions>,
        build: &mut BuildContext<'_, HostOptions, HostInput, HostEvent>,
    ) -> Result<Box<dyn Component<HostInput, HostEvent>>> {
        let HostOptions::M3508(options) = &node.options else {
            return Err(admission("device.dji-m3508 requires M3508 options"));
        };
        let device = Rc::new(RefCell::new(super::M3508Device::new(
            options.device.clone(),
        )?));
        let receiver = device.clone();
        let context = build.context();
        let connection = build.attach(
            "can",
            crate::runtime::CanAttachment {
                endpoint: crate::can::EndpointId::new(),
                receive: Rc::new(move |frame, _| {
                    receiver
                        .borrow_mut()
                        .receive(frame)
                        .map_err(|error| context.fail(error))
                }),
            },
        )?;
        let connection = Rc::new(RefCell::new(connection));
        let execution = match &options.plant {
            MotorPlant::FixedRotor {
                position_rad,
                velocity_rad_s,
            } => MotorExecution::Fixed(*position_rad, *velocity_rad_s),
            MotorPlant::RigidRotor(options) => {
                MotorExecution::Rigid(rotor::Rotor::new(*options)?)
            }
            MotorPlant::Joint { joint, gear_ratio } => {
                let send: Rc<RefCell<crate::runtime::CanConnection>> = connection.clone();
                let driver = super::joints::M3508JointDriver::new(
                    device.clone(),
                    *gear_ratio,
                    Box::new(move |frame| send.borrow_mut().send(frame)),
                )?;
                build.attach::<_, ()>(
                    "joint",
                    JointDriveBinding::new(joint, Rc::new(RefCell::new(driver)))?,
                )?;
                MotorExecution::Bound
            }
        };
        Ok(Box::new(Motor {
            device,
            execution,
            connection,
        }))
    }
    fn validate_topology(
        &self,
        topology: &Topology<HostOptions>,
        _: &[NodeDescription],
        _: &HostRegistry,
    ) -> Result<()> {
        let mut identities = BTreeSet::new();
        for node in &topology.nodes {
            let HostOptions::M3508(options) = &node.options else {
                continue;
            };
            for link in &topology.links {
                let peer = if link.source.node == node.name && link.source.port == "can" {
                    Some(&link.target)
                } else if link.target.node == node.name && link.target.port == "can" {
                    Some(&link.source)
                } else {
                    None
                };
                if let Some(peer) = peer {
                    if !identities.insert((peer.node.clone(), options.device.motor_id)) {
                        return Err(admission("M3508 motor IDs must be unique on each CAN bus"));
                    }
                }
            }
        }
        Ok(())
    }
}
