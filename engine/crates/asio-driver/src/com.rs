//! IClassFactory and IUnknown share the first three ABI slots.
//! The four classes have independent device indices and one common driver table.
use super::*;
pub(super) const UNKNOWN: Guid = Guid(0, 0, 0, [192, 0, 0, 0, 0, 0, 0, 70]);
const FACTORY: Guid = Guid(1, 0, 0, UNKNOWN.3);
pub(super) const POINTER: i32 = 0x80004003u32 as i32;
pub(super) const NO_INTERFACE: i32 = 0x80004002u32 as i32;
pub(super) static OBJECTS: AtomicU32 = AtomicU32::new(0);

pub(super) fn class(i: usize) -> Guid {
    Guid(
        echoline_asio_link::CLASS_PREFIX + i as u32,
        0x953b,
        0x4c12,
        [0xb2, 0x50, 0x38, 0x0f, 0xc4, 0x29, 0xa3, 0x15],
    )
}
#[repr(C)]
struct Factory {
    methods: &'static Methods,
    refs: AtomicU32,
    device: usize,
}
#[repr(C)]
struct Methods {
    query: unsafe extern "system" fn(*mut Factory, *const Guid, *mut *mut c_void) -> i32,
    add: unsafe extern "system" fn(*mut Factory) -> u32,
    release: unsafe extern "system" fn(*mut Factory) -> u32,
    create: unsafe extern "system" fn(*mut Factory, *mut c_void, *const Guid, *mut *mut c_void) -> i32,
    lock: unsafe extern "system" fn(*mut Factory, i32) -> i32,
}
static METHODS: Methods = Methods {
    query,
    add,
    release,
    create,
    lock,
};
unsafe extern "system" fn query(f: *mut Factory, id: *const Guid, out: *mut *mut c_void) -> i32 {
    if id.is_null() || out.is_null() {
        return POINTER;
    }
    *out = null_mut();
    if *id != UNKNOWN && *id != FACTORY {
        return NO_INTERFACE;
    }
    add(f);
    *out = f.cast();
    0
}
unsafe extern "system" fn add(f: *mut Factory) -> u32 {
    (*f).refs.fetch_add(1, Relaxed) + 1
}
unsafe extern "system" fn release(f: *mut Factory) -> u32 {
    let n = (*f).refs.fetch_sub(1, AcqRel) - 1;
    if n == 0 {
        drop(Box::from_raw(f));
        OBJECTS.fetch_sub(1, Release);
    }
    n
}
unsafe extern "system" fn create(f: *mut Factory, outer: *mut c_void, id: *const Guid, out: *mut *mut c_void) -> i32 {
    if out.is_null() {
        return POINTER;
    }
    *out = null_mut();
    if !outer.is_null() {
        return 0x80040110u32 as i32;
    }
    let p = Driver::make((*f).device);
    let result = query_interface(p, id, out);
    super::release(p);
    result
}
unsafe extern "system" fn lock(_: *mut Factory, on: i32) -> i32 {
    if on != 0 {
        OBJECTS.fetch_add(1, Relaxed);
    } else {
        OBJECTS.fetch_sub(1, Release);
    }
    0
}

#[unsafe(no_mangle)]
unsafe extern "system" fn DllGetClassObject(id: *const Guid, iid: *const Guid, out: *mut *mut c_void) -> i32 {
    if id.is_null() || out.is_null() {
        return POINTER;
    }
    *out = null_mut();
    let Some(device) = (0..=echoline_asio_link::INSERT_DEVICE).find(|&i| class(i) == *id) else {
        return 0x80040111u32 as i32;
    };
    OBJECTS.fetch_add(1, Relaxed);
    let f = Box::into_raw(Box::new(Factory {
        methods: &METHODS,
        refs: AtomicU32::new(1),
        device,
    }));
    let result = query(f, iid, out);
    release(f);
    result
}
#[unsafe(no_mangle)]
extern "system" fn DllCanUnloadNow() -> i32 {
    i32::from(OBJECTS.load(Acquire) != 0)
}
