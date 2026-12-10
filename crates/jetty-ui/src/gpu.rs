//! The GPU a window asks for (issue #310): `WGPU_POWER_PREF` in the window's own environment, when
//! set to a value wgpu accepts, overrides `[gpu] power_preference`, and the setting's default is
//! `low`. Windows the tray opens inherit the environment of the launch that started the server.
//!
//! This crate reads no environment: the composition root passes what wgpu's own parser,
//! [`wgpu::PowerPreference::from_env`], returned. The preference goes into the window's
//! [`crate::native_options`], which keeps every other part of egui-wgpu's default setup.

use egui_wgpu::wgpu;
use jetty_config::PowerPreference;

/// Where a window's power preference came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PowerSource {
    /// `WGPU_POWER_PREF`, set to a value wgpu accepts.
    Env,
    /// `[gpu] power_preference`: the file's value, or its default (`low`) when the file sets none.
    Setting,
}

impl PowerSource {
    /// The name the window's `gpu adapter` log line gives it: the variable or the setting's key.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Env => "WGPU_POWER_PREF",
            Self::Setting => "gpu.power_preference",
        }
    }
}

/// The power preference a window requests its adapter with, and where it came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuPower {
    /// What the adapter request asks for.
    pub preference: wgpu::PowerPreference,
    /// Where [`Self::preference`] came from.
    pub source: PowerSource,
}

impl GpuPower {
    /// The environment's preference when it has one, else the setting's. `env` is what
    /// [`wgpu::PowerPreference::from_env`] returned: `None` when `WGPU_POWER_PREF` is unset or
    /// holds a value wgpu does not accept.
    #[must_use]
    pub fn resolve(env: Option<wgpu::PowerPreference>, setting: PowerPreference) -> Self {
        match env {
            Some(preference) => Self {
                preference,
                source: PowerSource::Env,
            },
            None => Self {
                preference: wgpu_preference(setting),
                source: PowerSource::Setting,
            },
        }
    }
}

/// wgpu's preference for a configured one.
fn wgpu_preference(p: PowerPreference) -> wgpu::PowerPreference {
    match p {
        PowerPreference::High => wgpu::PowerPreference::HighPerformance,
        PowerPreference::None => wgpu::PowerPreference::None,
        // `Low`, and any preference a newer config adds before the window learns it.
        _ => wgpu::PowerPreference::LowPower,
    }
}

/// egui-wgpu's default setup ([`egui_wgpu::WgpuSetupCreateNew::without_display_handle`]: its
/// backends, instance flags, device descriptor, and no display handle, which eframe fills in),
/// with `power` as the adapter's power preference.
pub(crate) fn wgpu_setup(power: GpuPower) -> egui_wgpu::WgpuSetup {
    egui_wgpu::WgpuSetupCreateNew {
        power_preference: power.preference,
        ..egui_wgpu::WgpuSetupCreateNew::without_display_handle()
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    use wgpu::PowerPreference as Wgpu;

    const SETTINGS: [(PowerPreference, Wgpu); 3] = [
        (PowerPreference::Low, Wgpu::LowPower),
        (PowerPreference::High, Wgpu::HighPerformance),
        (PowerPreference::None, Wgpu::None),
    ];

    #[test]
    fn without_the_environment_the_setting_chooses() {
        for (setting, want) in SETTINGS {
            assert_eq!(
                GpuPower::resolve(None, setting),
                GpuPower {
                    preference: want,
                    source: PowerSource::Setting
                },
                "{setting:?}"
            );
        }
    }

    #[test]
    fn the_default_setting_asks_for_the_low_power_gpu() {
        let s = jetty_config::Settings::default();
        assert_eq!(
            GpuPower::resolve(None, s.gpu.power_preference).preference,
            Wgpu::LowPower
        );
    }

    #[test]
    fn the_environment_overrides_every_setting() {
        for env in [Wgpu::LowPower, Wgpu::HighPerformance, Wgpu::None] {
            for (setting, _) in SETTINGS {
                assert_eq!(
                    GpuPower::resolve(Some(env), setting),
                    GpuPower {
                        preference: env,
                        source: PowerSource::Env
                    },
                    "{env:?} over {setting:?}"
                );
            }
        }
    }

    #[test]
    fn each_source_names_its_knob() {
        assert_eq!(PowerSource::Env.name(), "WGPU_POWER_PREF");
        assert_eq!(PowerSource::Setting.name(), "gpu.power_preference");
    }

    #[test]
    fn the_setup_asks_for_the_preference_and_keeps_egui_wgpus_defaults() {
        let default = egui_wgpu::WgpuSetupCreateNew::without_display_handle();
        for (_, preference) in SETTINGS {
            let power = GpuPower {
                preference,
                source: PowerSource::Setting,
            };
            let egui_wgpu::WgpuSetup::CreateNew(mut got) = wgpu_setup(power) else {
                panic!("a new wgpu setup");
            };
            assert_eq!(got.power_preference, preference);
            // Everything else is egui-wgpu's default: the instance descriptor (backends, flags,
            // backend options, memory budget), no display handle (eframe fills it in) and no
            // adapter selector. The device descriptor is a closure, so it is not compared.
            got.power_preference = default.power_preference;
            assert_eq!(format!("{got:?}"), format!("{default:?}"), "{preference:?}");
        }
    }
}
