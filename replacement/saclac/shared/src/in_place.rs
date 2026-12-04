use core::{cell::{BorrowError, Cell, Ref, RefCell, RefMut, UnsafeCell}, mem::MaybeUninit, ptr::addr_of_mut};

#[macro_export]
macro_rules! place_field {
    ($slot:expr, $field:tt) => {
        $crate::in_place::project(core::ptr::addr_of_mut!((*($slot).as_mut_ptr()).$field))
    };
}

#[macro_export]
macro_rules! place_fields {
    ($slot:expr; $($field:tt = $value:expr),+ $(,)?) => {
        $($crate::place_field!($slot, $field).write($value);)+
    };
}

/// `field` must be aligned, writable and exclusive for `'a`.
#[doc(hidden)]
pub unsafe fn project<'a, T>(field: *mut T) -> &'a mut MaybeUninit<T> {
    unsafe { &mut *field.cast() }
}

pub fn elements<T, const N: usize>(slot: &mut MaybeUninit<[T; N]>) -> &mut [MaybeUninit<T>; N] {
    unsafe { &mut *slot.as_mut_ptr().cast() }
}

pub fn fill<T: Copy, const N: usize>(slot: &mut MaybeUninit<[T; N]>, value: T) {
    for item in elements(slot) { item.write(value); }
}

#[derive(Clone, Copy, PartialEq)]
#[repr(u8)]
enum State {
    Empty,
    Initializing,
    Ready,
}

/// Construction may leave a partial payload; references cannot escape until the ready transition.
#[repr(C)]
pub struct Storage<T> {
    value: UnsafeCell<MaybeUninit<T>>,
    state: Cell<State>,
}

impl<T> Storage<T> {
    pub const fn empty() -> Self {
        Self { value: UnsafeCell::new(MaybeUninit::zeroed()), state: Cell::new(State::Empty) }
    }

    pub fn get(&self) -> Option<&T> {
        (self.state.get() == State::Ready).then(|| unsafe { (&*self.value.get()).assume_init_ref() })
    }

    /// On `Ok`, `initialize` must have written a valid `T`. It must not publish references or
    /// leave resources requiring drop on failure.
    pub unsafe fn initialize<E>(&self, initialize: impl FnOnce(&mut MaybeUninit<T>) -> Result<(), E>) -> Result<&T, E> {
        assert!(self.state.get() == State::Empty, "storage has an initializer");
        self.state.set(State::Initializing);
        let reset = ResetOnFailure(&self.state);
        initialize(unsafe { &mut *self.value.get() })?;
        self.state.set(State::Ready);
        core::mem::forget(reset);
        Ok(unsafe { (&*self.value.get()).assume_init_ref() })
    }
}

impl<T> Drop for Storage<T> {
    fn drop(&mut self) {
        if *self.state.get_mut() == State::Ready {
            unsafe { self.value.get_mut().assume_init_drop() };
        }
    }
}

struct ResetOnFailure<'a>(&'a Cell<State>);

impl Drop for ResetOnFailure<'_> {
    fn drop(&mut self) { self.0.set(State::Empty); }
}

/// The value is valid whenever the cell is valid. The borrow gate covers all access to it.
pub struct InPlaceCell<T> {
    borrow: RefCell<()>,
    value: UnsafeCell<T>,
}

impl<T> InPlaceCell<T> {
    #[cfg(not(target_arch = "arm"))]
    pub const fn new(value: T) -> Self {
        Self { borrow: RefCell::new(()), value: UnsafeCell::new(value) }
    }

    /// The initializer must leave a valid `T` in the slot on return.
    pub unsafe fn initialize(slot: &mut MaybeUninit<Self>, initialize: impl FnOnce(&mut MaybeUninit<T>)) {
        let slot = slot.as_mut_ptr();
        unsafe {
            addr_of_mut!((*slot).borrow).write(RefCell::new(()));
            initialize(&mut *UnsafeCell::raw_get(addr_of_mut!((*slot).value)).cast());
        }
    }

    pub fn borrow(&self) -> Ref<'_, T> {
        Ref::map(self.borrow.borrow(), |_| unsafe { &*self.value.get() })
    }

    pub fn try_borrow(&self) -> Result<Ref<'_, T>, BorrowError> {
        self.borrow.try_borrow().map(|borrow| Ref::map(borrow, |_| unsafe { &*self.value.get() }))
    }

    pub fn borrow_mut(&self) -> RefMut<'_, T> {
        RefMut::map(self.borrow.borrow_mut(), |_| unsafe { &mut *self.value.get() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{catch_unwind, AssertUnwindSafe};

    #[test]
    fn publication_is_once_and_after_construction() {
        let storage = Storage::<u16>::empty();
        assert_eq!(storage.get(), None);
        unsafe {
            storage.initialize::<()>(|slot| {
                assert_eq!(storage.get(), None);
                slot.write(19);
                Ok(())
            })
        }.unwrap();
        assert_eq!(storage.get(), Some(&19));
        let second = catch_unwind(AssertUnwindSafe(|| unsafe { storage.initialize::<()>(|_| panic!("ran second initializer")) }));
        assert!(second.is_err());
        assert_eq!(storage.get(), Some(&19));
    }

    #[test]
    fn partial_payload_is_not_published_and_can_be_rewritten() {
        let storage = Storage::<[u8; 2]>::empty();
        let partial = |slot: &mut MaybeUninit<[u8; 2]>| {
            elements(slot)[0].write(23);
        };
        assert!(unsafe { storage.initialize(|slot| { partial(slot); Err(()) }) }.is_err());
        assert_eq!(storage.get(), None);
        assert!(catch_unwind(AssertUnwindSafe(|| unsafe {
            storage.initialize::<()>(|slot| { partial(slot); panic!("partial construction") })
        })).is_err());
        assert_eq!(storage.get(), None);
        unsafe { storage.initialize::<()>(|slot| { slot.write([2, 5]); Ok(()) }) }.unwrap();
        assert_eq!(storage.get(), Some(&[2, 5]));
    }

    #[test]
    fn borrow_gate_covers_shared_and_exclusive_views() {
        let storage = Storage::<InPlaceCell<u32>>::empty();
        let cell = unsafe {
            storage.initialize::<()>(|slot| {
                InPlaceCell::initialize(slot, |value| { value.write(7); });
                Ok(())
            })
        }.unwrap();
        let before = cell.borrow();
        assert_eq!(*cell.borrow(), 7);
        assert!(catch_unwind(AssertUnwindSafe(|| cell.borrow_mut())).is_err());
        drop(before);
        let mut update = cell.borrow_mut();
        *update = 11;
        assert!(catch_unwind(AssertUnwindSafe(|| cell.borrow())).is_err());
        drop(update);
        assert_eq!(*cell.borrow(), 11);
    }
}
