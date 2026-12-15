//! Pure, hardware-free keyboard LED capability and state tracking.
//!
//! Tracks the latest `EV_LED` indicator states sent by the compositor to the
//! virtual uinput keyboard so they can be forwarded to grabbed physical
//! keyboards (including keyboards hotplugged later).

use crate::keycode::{EV_LED, LED_MAX};

/// An LED state change to write to a physical keyboard (`EV_LED`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedOut {
    pub code: u16,
    pub value: i32,
}

/// Convert an `EVIOCGBIT(EV_LED, ...)` byte buffer into a `u16` bitmask.
pub fn led_mask_from_bytes(bytes: &[u8]) -> u16 {
    let lo = bytes.first().copied().unwrap_or(0);
    let hi = bytes.get(1).copied().unwrap_or(0);
    u16::from_le_bytes([lo, hi])
}

/// Return true if `led_mask` indicates support for `code`.
pub fn supports_led(led_mask: u16, code: u16) -> bool {
    code <= LED_MAX && (led_mask & (1u16 << code)) != 0
}

/// Latest known compositor LED states and optional local overrides for forwarding
/// and hotplug sync.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LedState {
    known_mask: u16,
    on_mask: u16,
    override_mask: u16,
    override_on_mask: u16,
}

impl LedState {
    pub const fn new() -> Self {
        Self {
            known_mask: 0,
            on_mask: 0,
            override_mask: 0,
            override_on_mask: 0,
        }
    }

    fn effective_on(&self, code: u16) -> bool {
        let bit = 1u16 << code;
        if (self.override_mask & bit) != 0 {
            (self.override_on_mask & bit) != 0
        } else {
            (self.on_mask & bit) != 0
        }
    }

    /// Apply a raw event read from `/dev/uinput`.
    ///
    /// Non-`EV_LED` events (such as `EV_REP` or `EV_SYN`) and out-of-range LED
    /// codes are ignored. Valid `EV_LED` events update the tracked compositor state
    /// and return a normalized `LedOut` (`0` or `1`) unless that LED is currently
    /// overridden by an IPC client.
    pub fn apply_event(&mut self, ev_type: u16, code: u16, value: i32) -> Option<LedOut> {
        if ev_type != EV_LED || code > LED_MAX {
            return None;
        }
        let bit = 1u16 << code;
        self.known_mask |= bit;
        let on = value != 0;
        if on {
            self.on_mask |= bit;
        } else {
            self.on_mask &= !bit;
        }
        if (self.override_mask & bit) != 0 {
            return None;
        }
        Some(LedOut {
            code,
            value: i32::from(on),
        })
    }

    /// Override a physical keyboard LED independently of compositor state.
    pub fn set_override(&mut self, code: u16, on: bool) -> Option<LedOut> {
        if code > LED_MAX {
            return None;
        }
        let bit = 1u16 << code;
        self.override_mask |= bit;
        if on {
            self.override_on_mask |= bit;
        } else {
            self.override_on_mask &= !bit;
        }
        Some(LedOut {
            code,
            value: i32::from(on),
        })
    }

    /// Release an LED override and restore the latest compositor-tracked state
    /// (defaulting to off if the compositor has never reported that LED).
    pub fn release_override(&mut self, code: u16) -> Option<LedOut> {
        if code > LED_MAX {
            return None;
        }
        let bit = 1u16 << code;
        self.override_mask &= !bit;
        self.override_on_mask &= !bit;
        Some(LedOut {
            code,
            value: i32::from((self.on_mask & bit) != 0),
        })
    }

    /// Release all active LED overrides and return restoration events.
    pub fn release_all_overrides(&mut self) -> Vec<LedOut> {
        let mut out = Vec::new();
        for code in 0..=LED_MAX {
            let bit = 1u16 << code;
            if (self.override_mask & bit) != 0
                && let Some(led) = self.release_override(code)
            {
                out.push(led);
            }
        }
        out
    }

    /// Return all known or overridden LED states supported by a device with
    /// `led_mask`, used to synchronize a newly grabbed or hotplugged physical
    /// keyboard.
    pub fn sync_events(&self, led_mask: u16) -> Vec<LedOut> {
        let mask = (self.known_mask | self.override_mask) & led_mask;
        let mut out = Vec::new();
        for code in 0..=LED_MAX {
            let bit = 1u16 << code;
            if (mask & bit) != 0 {
                out.push(LedOut {
                    code,
                    value: i32::from(self.effective_on(code)),
                });
            }
        }
        out
    }

    /// Filter a batch of LED updates down to the ones supported by `led_mask`.
    pub fn filter_for_device(leds: &[LedOut], led_mask: u16) -> Vec<LedOut> {
        leds.iter()
            .copied()
            .filter(|led| supports_led(led_mask, led.code))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keycode::{EV_KEY, EV_REP, EV_SYN, LED_CAPSL, LED_COMPOSE, LED_NUML, LED_SCROLLL};

    #[test]
    fn parses_led_bitmask_from_bytes() {
        assert_eq!(led_mask_from_bytes(&[]), 0);
        // Bits 0 (NUML), 1 (CAPSL), 2 (SCROLLL) -> 0b111 = 0x07
        let mask = led_mask_from_bytes(&[0x07, 0x00]);
        assert!(supports_led(mask, LED_NUML));
        assert!(supports_led(mask, LED_CAPSL));
        assert!(supports_led(mask, LED_SCROLLL));
        assert!(!supports_led(mask, LED_COMPOSE));
        assert!(!supports_led(mask, LED_MAX + 1));

        // High byte bit (LED_MISC = 8 -> byte 1 bit 0)
        let high = led_mask_from_bytes(&[0x02, 0x01]);
        assert!(supports_led(high, LED_CAPSL));
        assert!(supports_led(high, 8));
        assert!(!supports_led(high, LED_NUML));
    }

    #[test]
    fn ignores_non_led_and_out_of_range_events() {
        let mut state = LedState::new();
        assert_eq!(state.apply_event(EV_SYN, 0, 0), None);
        assert_eq!(state.apply_event(EV_KEY, 58, 1), None);
        assert_eq!(state.apply_event(EV_REP, 0, 250), None);
        assert_eq!(state.apply_event(EV_LED, LED_MAX + 1, 1), None);
        assert!(state.sync_events(u16::MAX).is_empty());
    }

    #[test]
    fn tracks_updates_normalizes_values_and_syncs_hotplugged_device() {
        let mut state = LedState::new();
        assert_eq!(
            state.apply_event(EV_LED, LED_CAPSL, 2),
            Some(LedOut {
                code: LED_CAPSL,
                value: 1,
            })
        );
        assert_eq!(
            state.apply_event(EV_LED, LED_NUML, 0),
            Some(LedOut {
                code: LED_NUML,
                value: 0,
            })
        );
        assert_eq!(
            state.apply_event(EV_LED, LED_SCROLLL, 1),
            Some(LedOut {
                code: LED_SCROLLL,
                value: 1,
            })
        );

        // Device that only supports NUML and CAPSL (not SCROLLL)
        let device_mask = (1u16 << LED_NUML) | (1u16 << LED_CAPSL);
        assert_eq!(
            state.sync_events(device_mask),
            vec![
                LedOut {
                    code: LED_NUML,
                    value: 0,
                },
                LedOut {
                    code: LED_CAPSL,
                    value: 1,
                },
            ]
        );

        // Turning CAPSL off updates stored state and still emits LedOut for forwarding.
        assert_eq!(
            state.apply_event(EV_LED, LED_CAPSL, 0),
            Some(LedOut {
                code: LED_CAPSL,
                value: 0,
            })
        );
        assert_eq!(
            state.sync_events(1u16 << LED_CAPSL),
            vec![LedOut {
                code: LED_CAPSL,
                value: 0,
            }]
        );
    }

    #[test]
    fn filters_led_batch_per_device_capabilities() {
        let batch = [
            LedOut {
                code: LED_NUML,
                value: 1,
            },
            LedOut {
                code: LED_CAPSL,
                value: 1,
            },
            LedOut {
                code: LED_COMPOSE,
                value: 1,
            },
        ];
        let capsl_only = 1u16 << LED_CAPSL;
        assert_eq!(
            LedState::filter_for_device(&batch, capsl_only),
            vec![LedOut {
                code: LED_CAPSL,
                value: 1,
            }]
        );
        assert!(LedState::filter_for_device(&batch, 0).is_empty());
    }

    #[test]
    fn override_blocks_compositor_and_restores_on_release() {
        let mut state = LedState::new();
        let capsl_mask = 1u16 << LED_CAPSL;

        // Compositor starts with CAPSL off.
        assert_eq!(
            state.apply_event(EV_LED, LED_CAPSL, 0),
            Some(LedOut {
                code: LED_CAPSL,
                value: 0,
            })
        );

        // Override turns CAPSL on.
        assert_eq!(
            state.set_override(LED_CAPSL, true),
            Some(LedOut {
                code: LED_CAPSL,
                value: 1,
            })
        );

        // Compositor update while overridden updates tracked state silently (returns None).
        assert_eq!(state.apply_event(EV_LED, LED_CAPSL, 1), None);

        // Override can turn CAPSL off even when compositor thinks it is on.
        assert_eq!(
            state.set_override(LED_CAPSL, false),
            Some(LedOut {
                code: LED_CAPSL,
                value: 0,
            })
        );
        assert_eq!(
            state.sync_events(capsl_mask),
            vec![LedOut {
                code: LED_CAPSL,
                value: 0,
            }]
        );

        // Releasing override restores compositor's tracked state (1).
        assert_eq!(
            state.release_override(LED_CAPSL),
            Some(LedOut {
                code: LED_CAPSL,
                value: 1,
            })
        );
        assert_eq!(
            state.sync_events(capsl_mask),
            vec![LedOut {
                code: LED_CAPSL,
                value: 1,
            }]
        );
    }

    #[test]
    fn release_all_overrides_restores_all_overridden_leds() {
        let mut state = LedState::new();
        assert_eq!(
            state.set_override(LED_CAPSL, true),
            Some(LedOut {
                code: LED_CAPSL,
                value: 1,
            })
        );
        assert_eq!(
            state.sync_events(1u16 << LED_CAPSL),
            vec![LedOut {
                code: LED_CAPSL,
                value: 1,
            }]
        );

        assert_eq!(
            state.release_all_overrides(),
            vec![LedOut {
                code: LED_CAPSL,
                value: 0,
            }]
        );
        assert!(state.release_all_overrides().is_empty());
    }
}
