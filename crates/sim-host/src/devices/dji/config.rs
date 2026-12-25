use super::{
    factory::{M3508Options, MotorPlant},
    DeviceOptions,
};
use crate::config::{
    assertions::{member, required, string, unsigned},
    scene::{finite_number, native_name, option_u64},
    yaml::{fields, parse_time, ManifestError, Result, Value},
};

pub(crate) fn parse_options(value: &Value, name: &str) -> Result<M3508Options> {
    let mapping = value
        .as_mapping()
        .ok_or_else(|| ManifestError::new(format!("node {name} requires a mapping")))?;
    let mut mandatory = vec!["kind", "motor_id", "plant"];
    match member(mapping, "plant").and_then(Value::as_str) {
        Some("joint") => mandatory.push("joint"),
        Some("fixed-rotor" | "rigid-rotor") => {
            mandatory.extend(["position_rad", "velocity_rad_s"]);
        }
        _ => {}
    }
    fields(
        value,
        &[
            "kind",
            "motor_id",
            "plant",
            "position_rad",
            "velocity_rad_s",
            "joint",
            "gear_ratio",
            "torque_per_amp",
            "command_timeout",
            "feedback_period",
            "temperature_c",
        ],
        &mandatory,
        name,
    )?;
    let number = |key: &str, default: f64| {
        member(mapping, key)
            .map(|value| finite_number(value, key))
            .unwrap_or(Ok(default))
    };
    let time = |key: &str, default: u64| {
        member(mapping, key)
            .map(|value| parse_time(value, key, false))
            .unwrap_or(Ok(default))
    };
    let defaults = DeviceOptions::default();
    let device = DeviceOptions {
        motor_id: unsigned(required(mapping, "motor_id"), 8, "motor_id")? as u8,
        torque_per_amp: number("torque_per_amp", defaults.torque_per_amp)?,
        command_timeout_ns: time("command_timeout", defaults.command_timeout_ns)?,
        feedback_period_ns: time("feedback_period", defaults.feedback_period_ns)?,
        temperature_c: option_u64(
            mapping,
            "temperature_c",
            defaults.temperature_c.into(),
            255,
            "temperature_c",
        )? as u8,
    };
    let plant = match string(required(mapping, "plant"), "motor plant")? {
        "joint" => {
            if member(mapping, "position_rad").is_some()
                || member(mapping, "velocity_rad_s").is_some()
            {
                return Err(ManifestError::new("joint motor initial state belongs to its world"));
            }
            MotorPlant::Joint {
                joint: native_name(required(mapping, "joint"), "joint name")?.into(),
                gear_ratio: number("gear_ratio", super::joints::M3508_P19_RATIO)?,
            }
        }
        kind @ ("fixed-rotor" | "rigid-rotor") => {
            if member(mapping, "joint").is_some() || member(mapping, "gear_ratio").is_some()
            {
                return Err(ManifestError::new("joint and gear_ratio require plant joint"));
            }
            let position_rad =
                finite_number(required(mapping, "position_rad"), "position_rad")?;
            let velocity_rad_s =
                finite_number(required(mapping, "velocity_rad_s"), "velocity_rad_s")?;
            if kind == "fixed-rotor" {
                MotorPlant::FixedRotor {
                    position_rad,
                    velocity_rad_s,
                }
            } else {
                MotorPlant::RigidRotor(crate::physics::rotor::RotorOptions {
                    initial_position: position_rad,
                    initial_velocity: velocity_rad_s,
                    ..Default::default()
                })
            }
        }
        _ => {
            return Err(ManifestError::new(
                "motor plant must be fixed-rotor, rigid-rotor or joint",
            ));
        }
    };
    Ok(M3508Options { device, plant })
}
