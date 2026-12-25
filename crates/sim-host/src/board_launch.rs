//! Fixed DM-MC02 native profile shared by stepped and free-running consumers.
use std::{ffi::OsString, path::Path};
pub const UARTS: &[&str] = &["uart1", "uart2", "uart3", "uart5", "uart7", "uart10"];
pub const CANS: &[&str] = &["can1", "can2", "can3"];
pub const SERIAL_SLOTS: &[&str] = &[
    "cosim", "uart1", "uart2", "uart3", "uart5", "uart7", "uart10", "can1", "can2", "can3", "usb",
];
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
#[cfg_attr(feature = "lab", derive(serde::Deserialize, serde::Serialize))]
#[cfg_attr(feature = "lab", serde(rename_all = "kebab-case"))]
pub enum BoardProfile {
    #[value(name = "STM32H723-MINIMAL", alias = "minimal")]
    #[cfg_attr(feature = "lab", serde(alias = "STM32H723-MINIMAL"))]
    Minimal,
    #[default]
    #[value(name = "DM-MC02", alias = "dm-mc02")]
    #[cfg_attr(feature = "lab", serde(alias = "DM-MC02"))]
    DmMc02,
    #[value(name = "STM32H723-EVAL", alias = "eval")]
    #[cfg_attr(feature = "lab", serde(alias = "STM32H723-EVAL"))]
    Eval,
}
impl BoardProfile {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Minimal => "STM32H723-MINIMAL",
            Self::DmMc02 => "DM-MC02",
            Self::Eval => "STM32H723-EVAL",
        }
    }

    pub fn uarts(self) -> &'static [&'static str] {
        match self {
            Self::Minimal => &[],
            Self::Eval => &UARTS[..2],
            Self::DmMc02 => UARTS,
        }
    }

    pub fn cans(self) -> &'static [&'static str] {
        match self {
            Self::Minimal => &[],
            Self::Eval => &CANS[..1],
            Self::DmMc02 => CANS,
        }
    }

    pub fn validate_imu(self, spi: u8, imu: ImuInput, up: [f64; 3]) -> Result<(), &'static str> {
        if spi != 2 {
            return Err("BMI088 supports only SPI2");
        }
        if self == Self::Minimal && imu != ImuInput::Off {
            return Err("STM32H723-MINIMAL has no BMI088");
        }
        if imu == ImuInput::Up {
            let length = up[0].hypot(up[1]).hypot(up[2]);
            if !length.is_finite() || length == 0.0 {
                return Err("imu-up requires a finite nonzero direction");
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
#[cfg_attr(feature = "lab", derive(serde::Deserialize, serde::Serialize))]
#[cfg_attr(feature = "lab", serde(rename_all = "snake_case"))]
pub enum ImuInput {
    #[default]
    Off,
    Stationary,
    Up,
}

pub fn parse_vector(value: &str) -> Result<[f64; 3], String> {
    let values = value.split([',', ':']).map(str::parse::<f64>)
        .collect::<Result<Vec<_>, _>>().map_err(|error| error.to_string())?;
    values.try_into().map_err(|_| "expected x,y,z".into())
}

pub fn machine_arguments(firmware: &Path) -> Vec<OsString> {
    machine_arguments_with(firmware, "dm-mc02".into(), Some(BoardProfile::DmMc02),
        [false; 3], ImuInput::Off, [0.0, 0.0, 1.0])
}

pub fn machine_arguments_with(
    firmware: &Path,
    mut machine: String,
    board: Option<BoardProfile>,
    host_ack: [bool; 3],
    imu: ImuInput,
    imu_up: [f64; 3],
) -> Vec<OsString> {
    if let Some(board) = board {
        machine.push_str(&format!(",board-profile={}", board.name()));
    }
    for (index, enabled) in host_ack.into_iter().enumerate() {
        if enabled {
            machine.push_str(&format!(",fdcan{}-host-ack=on", index + 1));
        }
    }
    match imu {
        ImuInput::Off => (),
        ImuInput::Stationary => machine.push_str(",imu-stationary=on"),
        ImuInput::Up => machine.push_str(&format!(
            ",imu-stationary=on,imu-up={}:{}:{}",
            imu_up[0], imu_up[1], imu_up[2]
        )),
    }
    vec![
        "-machine".into(),
        machine.into(),
        "-kernel".into(),
        firmware.as_os_str().to_owned(),
    ]
}
