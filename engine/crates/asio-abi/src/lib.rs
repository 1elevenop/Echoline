//! The ASIO driver interface: structures, constants and the method table. Used by the engine, which
//! loads ASIO drivers, and by our own virtual driver.
//!
//! Derived from `common/asio.h` and `common/iasiodrv.h` of the Steinberg ASIO SDK 2.3.5,
//! (c) 2026 Steinberg Media Technologies GmbH. This file is part of a work based on a Steinberg SDK.
//! It is subject to the license terms in `LICENSE.asiosdk`; Echoline uses the SDK under the GNU
//! General Public License version 3. Translated to Rust and shortened for Echoline on 2026-12-27.
//!
//! ASIO is a registered trademark of Steinberg Media Technologies GmbH.

#[cfg(not(target_pointer_width = "64"))]
compile_error!("The method table is only right on 64-bit systems.");

use std::ffi::{c_char, c_void};

/// 0 = false, 1 = true.
pub type Bool = i32;
/// One of the values in [`error`].
pub type Error = i32;

/// A 64-bit number in two halves, the high one first: samples or nanoseconds.
#[repr(C, packed(4))]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Split64 {
    pub hi: u32,
    pub lo: u32,
}

impl From<u64> for Split64 {
    fn from(x: u64) -> Self {
        Self {
            hi: (x >> 32) as u32,
            lo: x as u32,
        }
    }
}

impl From<Split64> for u64 {
    fn from(x: Split64) -> Self {
        u64::from(x.hi) << 32 | u64::from(x.lo)
    }
}

/// How the samples of a channel are stored. Big-endian and DSD types are left out: no Windows
/// driver for x64 needs the first, and the mixer cannot use the second.
pub mod sample_type {
    pub const INT16: i32 = 16;
    /// 3 bytes per sample.
    pub const INT24: i32 = 17;
    pub const INT32: i32 = 18;
    pub const FLOAT32: i32 = 19;
    pub const FLOAT64: i32 = 20;
    /// 4 bytes per sample, with the value in the low 16, 18, 20 or 24 bits.
    pub const INT32_LOW16: i32 = 24;
    pub const INT32_LOW18: i32 = 25;
    pub const INT32_LOW20: i32 = 26;
    pub const INT32_LOW24: i32 = 27;
}

pub mod error {
    pub const OK: i32 = 0;
    /// What `future` returns when it worked. `OK` is not enough there.
    pub const SUCCESS: i32 = 0x3f48_47a0;
    pub const NOT_PRESENT: i32 = -1000;
    pub const HARDWARE: i32 = -999;
    pub const INVALID_PARAMETER: i32 = -998;
    pub const INVALID_MODE: i32 = -997;
    pub const NOT_ADVANCING: i32 = -996;
    pub const NO_CLOCK: i32 = -995;
    pub const NO_MEMORY: i32 = -994;
}

/// What a driver can tell or ask the host through `Callbacks::message`.
pub mod message {
    /// Is the selector in `value` supported?
    pub const SELECTOR_SUPPORTED: i32 = 1;
    /// The host answers 2.
    pub const ENGINE_VERSION: i32 = 2;
    /// Close the driver and open it again, soon, but not inside this call.
    pub const RESET_REQUEST: i32 = 3;
    pub const BUFFER_SIZE_CHANGE: i32 = 4;
    pub const RESYNC_REQUEST: i32 = 5;
    pub const LATENCIES_CHANGED: i32 = 6;
    /// 1 = the driver must call `buffer_switch_time_info` in place of `buffer_switch`.
    pub const SUPPORTS_TIME_INFO: i32 = 7;
    pub const SUPPORTS_TIME_CODE: i32 = 8;
    pub const OVERLOAD: i32 = 15;
}

/// Selectors of `future`.
pub mod future {
    pub const CAN_TIME_INFO: i32 = 10;
    pub const CAN_REPORT_OVERLOAD: i32 = 0x2404_2012;
    /// The parameter is an [`InternalBufferInfo`](super::InternalBufferInfo).
    pub const GET_INTERNAL_BUFFER_SAMPLES: i32 = 0x2504_2012;
}

/// Bits of `TimeInfo::flags`.
pub mod time_flag {
    pub const SYSTEM_TIME: u32 = 1;
    pub const SAMPLE_POSITION: u32 = 1 << 1;
    pub const SAMPLE_RATE: u32 = 1 << 2;
    pub const SPEED: u32 = 1 << 3;
    pub const SAMPLE_RATE_CHANGED: u32 = 1 << 4;
    pub const CLOCK_SOURCE_CHANGED: u32 = 1 << 5;
}

/// Bytes a driver may write in `get_driver_name`, with the final zero.
pub const DRIVER_NAME: usize = 32;
/// Bytes a driver may write in `get_error_message`, with the final zero.
pub const ERROR_MESSAGE: usize = 124;

#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub struct BufferInfo {
    pub is_input: Bool,
    pub channel: i32,
    /// The two halves; the driver fills them in.
    pub buffers: [*mut c_void; 2],
}

#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub struct ChannelInfo {
    /// `channel` and `is_input` are the question, the rest is the answer.
    pub channel: i32,
    pub is_input: Bool,
    pub is_active: Bool,
    pub group: i32,
    pub sample_type: i32,
    pub name: [c_char; 32],
}

#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub struct ClockSource {
    pub index: i32,
    pub channel: i32,
    pub group: i32,
    pub is_current: Bool,
    pub name: [c_char; 32],
}

#[repr(C, packed(4))]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct InternalBufferInfo {
    pub input: i32,
    pub output: i32,
}

#[repr(C, packed(4))]
#[derive(Clone, Copy, Default)]
pub struct TimeInfo {
    /// 1 = normal speed.
    pub speed: f64,
    /// Nanoseconds, from the clock of `timeGetTime`.
    pub system_time: Split64,
    pub sample_position: Split64,
    pub sample_rate: f64,
    pub flags: u32,
    pub reserved: [u8; 12],
}

#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub struct TimeCode {
    pub speed: f64,
    pub samples: Split64,
    pub flags: u32,
    pub future: [u8; 64],
}

#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub struct Time {
    pub reserved: [i32; 4],
    pub info: TimeInfo,
    pub code: TimeCode,
}

/// The host's functions. The driver must not call `buffer_switch` after `stop` has returned.
/// None of them says which driver calls.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub struct Callbacks {
    /// (half to use now, process at once)
    pub buffer_switch: unsafe extern "C" fn(i32, Bool),
    /// 0 = the rate is not known.
    pub sample_rate_did_change: unsafe extern "C" fn(f64),
    /// (selector, value, message, option)
    pub message: unsafe extern "C" fn(i32, i32, *mut c_void, *mut f64) -> i32,
    pub buffer_switch_time_info: unsafe extern "C" fn(*mut Time, i32, Bool) -> *mut Time,
}

/// A COM class or interface ID.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Guid(pub u32, pub u16, pub u16, pub [u8; 8]);

/// A driver object: a COM object with the methods of [`Vtable`]. Its interface ID is the class ID
/// of the driver.
#[repr(C)]
pub struct Asio {
    pub vtable: *const Vtable,
}

type This = *mut Asio;

/// The methods in the order of the SDK. Every one must be called on the thread that made the
/// object, except `get_sample_position` and `output_ready`, which belong in `buffer_switch`.
#[repr(C)]
pub struct Vtable {
    pub query_interface: unsafe extern "system" fn(This, *const Guid, *mut *mut c_void) -> i32,
    pub add_ref: unsafe extern "system" fn(This) -> u32,
    pub release: unsafe extern "system" fn(This) -> u32,
    /// The parameter is a window handle. Returns a [`Bool`], not an [`Error`].
    pub init: unsafe extern "system" fn(This, *mut c_void) -> Bool,
    pub get_driver_name: unsafe extern "system" fn(This, *mut c_char),
    pub get_driver_version: unsafe extern "system" fn(This) -> i32,
    pub get_error_message: unsafe extern "system" fn(This, *mut c_char),
    pub start: unsafe extern "system" fn(This) -> Error,
    pub stop: unsafe extern "system" fn(This) -> Error,
    /// (inputs, outputs)
    pub get_channels: unsafe extern "system" fn(This, *mut i32, *mut i32) -> Error,
    /// (input, output)
    pub get_latencies: unsafe extern "system" fn(This, *mut i32, *mut i32) -> Error,
    /// (min, max, preferred, granularity)
    pub get_buffer_size: unsafe extern "system" fn(This, *mut i32, *mut i32, *mut i32, *mut i32) -> Error,
    pub can_sample_rate: unsafe extern "system" fn(This, f64) -> Error,
    pub get_sample_rate: unsafe extern "system" fn(This, *mut f64) -> Error,
    pub set_sample_rate: unsafe extern "system" fn(This, f64) -> Error,
    /// The number is the room in the list, then the number of sources.
    pub get_clock_sources: unsafe extern "system" fn(This, *mut ClockSource, *mut i32) -> Error,
    pub set_clock_source: unsafe extern "system" fn(This, i32) -> Error,
    /// (samples, nanoseconds)
    pub get_sample_position: unsafe extern "system" fn(This, *mut Split64, *mut Split64) -> Error,
    pub get_channel_info: unsafe extern "system" fn(This, *mut ChannelInfo) -> Error,
    /// (channels, number of channels, frames, callbacks). The callbacks must live until
    /// `dispose_buffers`.
    pub create_buffers: unsafe extern "system" fn(This, *mut BufferInfo, i32, i32, *const Callbacks) -> Error,
    pub dispose_buffers: unsafe extern "system" fn(This) -> Error,
    pub control_panel: unsafe extern "system" fn(This) -> Error,
    pub future: unsafe extern "system" fn(This, i32, *mut c_void) -> Error,
    pub output_ready: unsafe extern "system" fn(This) -> Error,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    // The numbers come from a C++ program that was compiled with the headers of the SDK 2.3.5
    // (MSVC, x64). It also called every slot of the method table.

    #[test]
    fn structures_have_the_layout_of_the_sdk() {
        assert_eq!(size_of::<Split64>(), 8);
        assert_eq!((offset_of!(Split64, hi), offset_of!(Split64, lo)), (0, 4));
        assert_eq!(size_of::<BufferInfo>(), 24);
        assert_eq!(
            (offset_of!(BufferInfo, channel), offset_of!(BufferInfo, buffers)),
            (4, 8)
        );
        assert_eq!(size_of::<ChannelInfo>(), 52);
        assert_eq!(
            [
                offset_of!(ChannelInfo, is_active),
                offset_of!(ChannelInfo, group),
                offset_of!(ChannelInfo, sample_type),
                offset_of!(ChannelInfo, name)
            ],
            [8, 12, 16, 20]
        );
        assert_eq!(size_of::<ClockSource>(), 48);
        assert_eq!(
            (offset_of!(ClockSource, is_current), offset_of!(ClockSource, name)),
            (12, 16)
        );
        assert_eq!(size_of::<InternalBufferInfo>(), 8);
        assert_eq!(size_of::<TimeInfo>(), 48);
        assert_eq!(
            [
                offset_of!(TimeInfo, system_time),
                offset_of!(TimeInfo, sample_position),
                offset_of!(TimeInfo, sample_rate),
                offset_of!(TimeInfo, flags)
            ],
            [8, 16, 24, 32]
        );
        assert_eq!(size_of::<TimeCode>(), 84);
        assert_eq!(
            [
                offset_of!(TimeCode, samples),
                offset_of!(TimeCode, flags),
                offset_of!(TimeCode, future)
            ],
            [8, 16, 20]
        );
        assert_eq!(size_of::<Time>(), 148);
        assert_eq!((offset_of!(Time, info), offset_of!(Time, code)), (16, 64));
        assert_eq!(size_of::<Callbacks>(), 32);
        assert_eq!(
            [
                offset_of!(Callbacks, buffer_switch),
                offset_of!(Callbacks, sample_rate_did_change),
                offset_of!(Callbacks, message),
                offset_of!(Callbacks, buffer_switch_time_info)
            ],
            [0, 8, 16, 24]
        );
        assert_eq!(size_of::<Guid>(), 16);
    }

    #[test]
    fn methods_have_the_order_of_the_sdk() {
        macro_rules! slots {
            ($($m:ident)*) => { [$((stringify!($m), offset_of!(Vtable, $m) / 8)),*] };
        }
        let slots = slots!(query_interface add_ref release init get_driver_name get_driver_version
            get_error_message start stop get_channels get_latencies get_buffer_size can_sample_rate
            get_sample_rate set_sample_rate get_clock_sources set_clock_source get_sample_position
            get_channel_info create_buffers dispose_buffers control_panel future output_ready);
        for (i, (name, slot)) in slots.into_iter().enumerate() {
            assert_eq!(slot, i, "{name}");
        }
        assert_eq!(size_of::<Vtable>(), 24 * 8);
    }

    #[test]
    fn halves_make_the_same_number() {
        for x in [0, 1, 0xffff_ffff, 0x1_0000_0000, 0x0123_4567_89ab_cdef, u64::MAX] {
            let s = Split64::from(x);
            assert_eq!(u64::from(s), x);
        }
        let s = Split64::from(0x0123_4567_89ab_cdef);
        assert_eq!((s.hi, s.lo), (0x0123_4567, 0x89ab_cdef));
    }
}
