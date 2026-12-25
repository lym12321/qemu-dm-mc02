#[cfg(any(
    feature = "devices",
    feature = "machine",
    feature = "worker",
    feature = "lab"
))]
pub mod bmi088;
#[cfg(feature = "devices")]
pub mod dji;
#[cfg(feature = "referee")]
pub mod referee;

#[cfg(all(feature = "simulation", feature = "devices"))]
pub(crate) const M3508_KIND: &str = "device.dji-m3508";
#[cfg(all(feature = "simulation", feature = "referee"))]
pub(crate) const REFEREE_KIND: &str = "device.referee";

#[cfg(all(feature = "simulation", any(feature = "devices", feature = "referee")))]
pub(crate) fn register(registry: &mut crate::runtime::HostRegistry) -> sim_core::Result<()> {
    #[cfg(feature = "referee")]
    registry.register(REFEREE_KIND, referee::factory::RefereeFactory)?;
    #[cfg(feature = "devices")]
    registry.register(M3508_KIND, dji::factory::M3508Factory)?;
    Ok(())
}
