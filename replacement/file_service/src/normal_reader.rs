//! Backend operations for the ordinary (non-redirected) file reader. The
//! transport owns request admission, reader keys and completion delivery;
//! a backend owns the file operation. Operands are transport-specific types,
//! not assumed to have a shared wire representation.

pub struct OpenRead<P, K, O> { pub path: P, pub reader: K, pub options: O }
pub struct Read<K, B> { pub reader: K, pub output: B }
pub struct Seek<K, S> { pub reader: K, pub from: S }
pub struct Close<K> { pub reader: K }

pub trait Operation { type Value; }
impl<P, K, O> Operation for OpenRead<P, K, O> { type Value = (); }
impl<K, B> Operation for Read<K, B> { type Value = u32; }
// A retained seek acknowledges without a position; an owned seek may return one.
impl<K, S> Operation for Seek<K, S> { type Value = Option<u64>; }
impl<K> Operation for Close<K> { type Value = (); }

/// File-operation value and untranslated outcome remain independent (e.g. a
/// read may deliver a count alongside a failure). The caller translates once.
pub struct Reply<V, S> { pub value: V, pub status: S }

impl<V, S> Reply<V, S> {
    pub fn translate_status<T>(self, translate: impl FnOnce(S) -> T) -> Reply<V, T> {
        Reply { value: self.value, status: translate(self.status) }
    }
    pub fn map_value<T>(self, map: impl FnOnce(V) -> T) -> Reply<T, S> {
        Reply { value: map(self.value), status: self.status }
    }
}

/// Each operation has its own operand and response types. Retained transports
/// can implement only the operations they already expose; an owned backend
/// can implement all four without borrowing a guest buffer or exporting keys.
pub trait Backend<R: Operation> {
    type Status;
    fn execute(&mut self, request: R) -> Reply<R::Value, Self::Status>;
}
