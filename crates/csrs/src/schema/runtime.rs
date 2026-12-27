//! Runtime support for the generated schema wrappers (hand-written; the
//! generator in `tools/schemagen` only writes `mod.rs`, `enums.rs` and
//! `classes.rs`).
//!
//! Everything here is generic or `#[inline]`, so the SDK itself stays cheap
//! to compile: accessor code is only instantiated in plugins that use it.

use std::ffi::{CStr as StdCStr, c_char, c_void};
use std::marker::PhantomData;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicI32, Ordering};

use crate::entity::{Entity, Vector};

// ---------------------------------------------------------------------------
// Plain value types used by schema fields
// ---------------------------------------------------------------------------

/// Euler angles (pitch, yaw, roll) in degrees; same layout as [`Vector`].
pub type QAngle = Vector;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vector2D {
    pub x: f32,
    pub y: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vector4D {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Quaternion {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

/// 8-bit RGBA color (`Color` in the schema).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
        Color { r, g, b, a }
    }
    pub const fn rgb(r: u8, g: u8, b: u8) -> Color {
        Color { r, g, b, a: 255 }
    }
    /// The same colour, this opaque (0 invisible, 255 solid).
    pub const fn alpha(self, a: u8) -> Color {
        Color { a, ..self }
    }
    pub const BLACK: Color = Color::rgb(0, 0, 0);
    pub const WHITE: Color = Color::rgb(255, 255, 255);
    pub const RED: Color = Color::rgb(255, 0, 0);
    pub const GREEN: Color = Color::rgb(0, 255, 0);
    pub const BLUE: Color = Color::rgb(0, 0, 255);
    pub const YELLOW: Color = Color::rgb(255, 255, 0);
}

// ---------------------------------------------------------------------------
// Class wrappers
// ---------------------------------------------------------------------------

/// Implemented by every generated schema class wrapper. Bring it into scope
/// (`use csrs::schema::*`) for `from_ptr`, `as_ptr` and `cast`.
///
/// # Safety
/// Implementors must be `#[repr(transparent)]` wrappers over `NonNull<c_void>`.
pub unsafe trait SchemaClass: Copy + 'static {
    /// The schema class name (e.g. `"CCSPlayerPawn"`).
    const CLASS_NAME: &'static str;

    /// Wraps a pointer without checking it.
    ///
    /// # Safety
    /// `p` must point to a live object of this class (or a derived class).
    #[inline]
    unsafe fn from_nonnull(p: NonNull<c_void>) -> Self {
        const { assert!(std::mem::size_of::<Self>() == std::mem::size_of::<NonNull<c_void>>()) };
        unsafe { std::mem::transmute_copy(&p) }
    }
    #[inline]
    fn as_nonnull(&self) -> NonNull<c_void> {
        const { assert!(std::mem::size_of::<Self>() == std::mem::size_of::<NonNull<c_void>>()) };
        unsafe { std::mem::transmute_copy(self) }
    }
    /// Wraps a raw pointer (`None` if null).
    ///
    /// # Safety
    /// `p` must point to a live object of this class (or a derived class).
    #[inline]
    unsafe fn from_ptr(p: *mut c_void) -> Option<Self> {
        NonNull::new(p).map(|p| unsafe { Self::from_nonnull(p) })
    }
    #[inline]
    fn as_ptr(&self) -> *mut c_void {
        self.as_nonnull().as_ptr()
    }
    /// Reinterprets this object as another schema class (e.g. a derived one).
    ///
    /// # Safety
    /// The object must actually be a `T` (or derive from it).
    #[inline]
    unsafe fn cast<T: SchemaClass>(&self) -> T {
        unsafe { T::from_nonnull(self.as_nonnull()) }
    }
    /// Size in bytes of this class in the running game (from the schema system,
    /// cached per plugin load), or `None` if the game doesn't know it.
    #[inline]
    fn class_size() -> Option<usize> {
        class_size(Self::CLASS_NAME)
    }
}

static CLASS_SIZES: std::sync::Mutex<Vec<(&'static str, usize)>> = std::sync::Mutex::new(Vec::new());

/// Runtime size of a schema class (0 = unknown), cached per plugin load.
#[doc(hidden)]
pub fn class_size(class: &'static str) -> Option<usize> {
    let mut cache = CLASS_SIZES.lock().unwrap_or_else(|p| p.into_inner());
    let n = match cache.iter().find(|(c, _)| *c == class) {
        Some(&(_, n)) => n,
        None => {
            let n = crate::entity::schema_class_size(class).unwrap_or(0);
            cache.push((class, n));
            n
        }
    };
    (n > 0).then_some(n)
}

/// Wrappers of classes deriving from `CEntityInstance`.
///
/// # Safety
/// Only for entity classes.
pub unsafe trait EntityClass: SchemaClass {
    /// Views an [`Entity`] as this class.
    ///
    /// # Safety
    /// The entity must be of this class (or a derived class).
    #[inline]
    unsafe fn from_entity(e: Entity) -> Self {
        unsafe { Self::from_nonnull(NonNull::new(e.as_ptr()).expect("null entity")) }
    }
    /// This entity as an untyped [`Entity`] (index, handle, classname, teleport, ...).
    #[inline]
    fn as_entity(&self) -> Entity {
        Entity::from_ptr(self.as_ptr())
    }
}

impl<T: EntityClass> From<T> for Entity {
    #[inline]
    fn from(v: T) -> Entity {
        Entity::from_ptr(v.as_nonnull().as_ptr())
    }
}

// ---------------------------------------------------------------------------
// Offsets
// ---------------------------------------------------------------------------

const UNRESOLVED: i32 = i32::MIN;

/// A schema field whose offset is resolved by name on first use and cached
/// for the plugin's lifetime (statics are wiped on hot reload).
pub struct Field {
    class: &'static str,
    name: &'static str,
    off: AtomicI32,
}

impl Field {
    pub const fn new(class: &'static str, name: &'static str) -> Field {
        Field { class, name, off: AtomicI32::new(UNRESOLVED) }
    }
    pub fn class(&self) -> &'static str {
        self.class
    }
    pub fn name(&self) -> &'static str {
        self.name
    }
    /// Byte offset of the field, or `None` if the running game doesn't have it.
    #[inline]
    pub fn offset(&self) -> Option<usize> {
        match self.off.load(Ordering::Relaxed) {
            UNRESOLVED => self.resolve(),
            v if v >= 0 => Some(v as usize),
            _ => None,
        }
    }
    #[cold]
    #[inline(never)]
    fn resolve(&self) -> Option<usize> {
        let v = crate::entity::schema_offset(self.class, self.name).filter(|v| *v >= 0).unwrap_or(-1);
        self.off.store(v, Ordering::Relaxed);
        (v >= 0).then_some(v as usize)
    }
}

// ---------------------------------------------------------------------------
// Field value codecs
// ---------------------------------------------------------------------------

/// How a field type is read from memory.
///
/// # Safety
/// `SIZE` must be the in-memory size of the C++ type and `read` must accept
/// any bit pattern of that size.
pub unsafe trait Value {
    type Out: Default;
    const SIZE: usize;
    /// # Safety
    /// `p` must be valid for reading `SIZE` bytes.
    unsafe fn read(p: *const u8) -> Self::Out;
}

/// How a field type is written.
///
/// # Safety
/// `write` must store a valid value of `Self::SIZE` bytes.
pub unsafe trait WriteValue: Value {
    type In;
    /// # Safety
    /// `p` must be valid for writing `SIZE` bytes.
    unsafe fn write(p: *mut u8, v: Self::In);
}

/// Plain-old-data: every bit pattern is a valid value.
///
/// # Safety
/// Only for `Copy` types without padding or invalid bit patterns.
pub unsafe trait Pod: Copy + Default {}

macro_rules! pod {
    ($($t:ty),*) => { $(unsafe impl Pod for $t {})* };
}
pod!(i8, u8, i16, u16, i32, u32, i64, u64, f32, f64, Vector, Vector2D, Vector4D, Quaternion, Color);

unsafe impl<T: Pod> Value for T {
    type Out = T;
    const SIZE: usize = std::mem::size_of::<T>();
    #[inline]
    unsafe fn read(p: *const u8) -> T {
        unsafe { std::ptr::read_unaligned(p as *const T) }
    }
}

unsafe impl<T: Pod> WriteValue for T {
    type In = T;
    #[inline]
    unsafe fn write(p: *mut u8, v: T) {
        unsafe { std::ptr::write_unaligned(p as *mut T, v) }
    }
}

unsafe impl Value for bool {
    type Out = bool;
    const SIZE: usize = 1;
    #[inline]
    unsafe fn read(p: *const u8) -> bool {
        unsafe { *p != 0 }
    }
}

unsafe impl WriteValue for bool {
    type In = bool;
    #[inline]
    unsafe fn write(p: *mut u8, v: bool) {
        unsafe { *p = v as u8 }
    }
}

/// `CHandle<T>`: reads as `Option<T>` (`None` for the invalid handle or a dead entity).
pub struct Handle<T>(PhantomData<T>);

use csrs_abi::INVALID_ENTITY_HANDLE as INVALID_HANDLE;

unsafe impl<T: EntityClass> Value for Handle<T> {
    type Out = Option<T>;
    const SIZE: usize = 4;
    #[inline]
    unsafe fn read(p: *const u8) -> Option<T> {
        let h = unsafe { std::ptr::read_unaligned(p as *const u32) };
        if h == INVALID_HANDLE {
            return None;
        }
        let e = Entity::from_handle(h)?;
        NonNull::new(e.as_ptr()).map(|p| unsafe { T::from_nonnull(p) })
    }
}

unsafe impl<T: EntityClass> WriteValue for Handle<T> {
    type In = Option<T>;
    #[inline]
    unsafe fn write(p: *mut u8, v: Option<T>) {
        let h = v.map(|e| Entity::from_ptr(e.as_nonnull().as_ptr()).handle()).unwrap_or(INVALID_HANDLE);
        unsafe { std::ptr::write_unaligned(p as *mut u32, h) }
    }
}

/// `CEntityHandle`: an untyped entity handle.
pub struct EntityHandle;

unsafe impl Value for EntityHandle {
    type Out = Option<Entity>;
    const SIZE: usize = 4;
    #[inline]
    unsafe fn read(p: *const u8) -> Option<Entity> {
        let h = unsafe { std::ptr::read_unaligned(p as *const u32) };
        if h == INVALID_HANDLE { None } else { Entity::from_handle(h) }
    }
}

unsafe impl WriteValue for EntityHandle {
    type In = Option<Entity>;
    #[inline]
    unsafe fn write(p: *mut u8, v: Option<Entity>) {
        let h = v.map(|e| e.handle()).unwrap_or(INVALID_HANDLE);
        unsafe { std::ptr::write_unaligned(p as *mut u32, h) }
    }
}

/// `T *`: reads as `Option<T>`.
pub struct Ptr<T>(PhantomData<T>);

unsafe impl<T: SchemaClass> Value for Ptr<T> {
    type Out = Option<T>;
    const SIZE: usize = 8;
    #[inline]
    unsafe fn read(p: *const u8) -> Option<T> {
        let v = unsafe { std::ptr::read_unaligned(p as *const *mut c_void) };
        NonNull::new(v).map(|p| unsafe { T::from_nonnull(p) })
    }
}

/// Any type whose first member is a `const char *` (`char *`, `CUtlString`,
/// `CUtlSymbolLarge`, `CGlobalSymbol`): reads as `String` (null -> empty).
pub struct CStr;

unsafe impl Value for CStr {
    type Out = String;
    const SIZE: usize = 8;
    #[inline]
    unsafe fn read(p: *const u8) -> String {
        let s = unsafe { std::ptr::read_unaligned(p as *const *const c_char) };
        if s.is_null() {
            return String::new();
        }
        unsafe { StdCStr::from_ptr(s) }.to_string_lossy().into_owned()
    }
}

// ---------------------------------------------------------------------------
// Accessors used by the generated code
// ---------------------------------------------------------------------------

#[inline]
fn field_addr(obj: NonNull<c_void>, f: &Field) -> Option<*mut u8> {
    let off = f.offset()?;
    Some(unsafe { (obj.as_ptr() as *mut u8).add(off) })
}

#[inline]
fn notify(obj: NonNull<c_void>, f: &Field) {
    if let Some(off) = f.offset() {
        unsafe { (crate::private::host().state_changed)(obj.as_ptr(), off as i32) }
    }
}

// Generated accessors pass their class's field table and the field's index
// (cheaper to compile than indexing in ~10k accessor bodies).

#[doc(hidden)]
#[inline]
pub fn get<V: Value>(obj: NonNull<c_void>, t: &'static [Field], i: usize) -> V::Out {
    match field_addr(obj, &t[i]) {
        Some(p) => unsafe { V::read(p) },
        None => V::Out::default(),
    }
}

#[doc(hidden)]
#[inline]
pub fn set<V: WriteValue>(obj: NonNull<c_void>, t: &'static [Field], i: usize, v: V::In, notify_change: bool) -> bool {
    let f = &t[i];
    let Some(p) = field_addr(obj, f) else { return false };
    unsafe { V::write(p, v) };
    if notify_change {
        notify(obj, f);
    }
    true
}

/// Non-generic accessors for the common primitive types.
macro_rules! prim_accessors {
    ($($t:ty => $get:ident, $set:ident;)*) => {$(
        #[doc(hidden)]
        #[inline]
        pub fn $get(obj: NonNull<c_void>, t: &'static [Field], i: usize) -> $t {
            get::<$t>(obj, t, i)
        }
        #[doc(hidden)]
        #[inline]
        pub fn $set(obj: NonNull<c_void>, t: &'static [Field], i: usize, v: $t, notify_change: bool) -> bool {
            set::<$t>(obj, t, i, v, notify_change)
        }
    )*};
}

prim_accessors! {
    bool => get_bool, set_bool;
    i8 => get_i8, set_i8;
    u8 => get_u8, set_u8;
    i16 => get_i16, set_i16;
    u16 => get_u16, set_u16;
    i32 => get_i32, set_i32;
    u32 => get_u32, set_u32;
    i64 => get_i64, set_i64;
    u64 => get_u64, set_u64;
    f32 => get_f32, set_f32;
    f64 => get_f64, set_f64;
    Vector => get_vector, set_vector;
    Color => get_color, set_color;
}

#[doc(hidden)]
#[inline]
pub fn get_str(obj: NonNull<c_void>, t: &'static [Field], i: usize) -> String {
    get::<CStr>(obj, t, i)
}

#[doc(hidden)]
#[inline]
pub fn embedded<T: SchemaClass>(obj: NonNull<c_void>, t: &'static [Field], i: usize) -> Option<T> {
    let p = field_addr(obj, &t[i])?;
    NonNull::new(p as *mut c_void).map(|p| unsafe { T::from_nonnull(p) })
}

#[doc(hidden)]
#[inline]
pub fn utl_vector<V: Value>(obj: NonNull<c_void>, t: &'static [Field], i: usize) -> UtlVector<V> {
    UtlVector { base: field_addr(obj, &t[i]).unwrap_or(std::ptr::null_mut()), _p: PhantomData }
}

#[doc(hidden)]
#[inline]
pub fn array<V: Value>(obj: NonNull<c_void>, t: &'static [Field], i: usize, len: usize, notify_change: bool) -> Array<V> {
    let f = &t[i];
    match field_addr(obj, f) {
        Some(base) => Array { base, len, owner: notify_change.then_some((obj, f)), _p: PhantomData },
        None => Array { base: std::ptr::null_mut(), len: 0, owner: None, _p: PhantomData },
    }
}

#[doc(hidden)]
#[inline]
pub fn get_fixed_str(obj: NonNull<c_void>, t: &'static [Field], i: usize, cap: usize) -> String {
    let Some(p) = field_addr(obj, &t[i]) else { return String::new() };
    let bytes = unsafe { std::slice::from_raw_parts(p as *const u8, cap) };
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(cap);
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// Writes a `char[cap]` field, truncated (on a UTF-8 boundary) to fit with its NUL.
#[doc(hidden)]
#[inline]
pub fn set_fixed_str(obj: NonNull<c_void>, t: &'static [Field], i: usize, cap: usize, v: &str, notify_change: bool) -> bool {
    let f = &t[i];
    let Some(p) = field_addr(obj, f) else { return false };
    if cap == 0 {
        return false;
    }
    let mut n = v.len().min(cap - 1);
    while !v.is_char_boundary(n) {
        n -= 1;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(v.as_ptr(), p, n);
        *p.add(n) = 0;
    }
    if notify_change {
        notify(obj, f);
    }
    true
}

// ---------------------------------------------------------------------------
// Collections
// ---------------------------------------------------------------------------

/// View of a `CUtlVector<T>` / `CNetworkUtlVectorBase<T>` field (read-only).
///
/// Layout (hl2sdk `CUtlVectorBase` + `CUtlVectorMemory_Growable`):
/// `{ int m_Size; T *m_pMemory; int m_nAllocationCount; int m_nGrowSize; }`.
/// Like the wrappers, only valid during the current handler call.
pub struct UtlVector<V> {
    base: *mut u8,
    _p: PhantomData<V>,
}

impl<V> Clone for UtlVector<V> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<V> Copy for UtlVector<V> {}

impl<V: Value> UtlVector<V> {
    /// Number of elements (0 if the field couldn't be resolved).
    pub fn len(&self) -> usize {
        if self.base.is_null() {
            return 0;
        }
        utl_len(self.base)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn data(&self) -> *const u8 {
        unsafe { std::ptr::read_unaligned(self.base.add(8) as *const *const u8) }
    }
    /// Element `i`, or `None` if out of range.
    pub fn get(&self, i: usize) -> Option<V::Out> {
        if i >= self.len() {
            return None;
        }
        Some(unsafe { V::read(self.data().add(i * V::SIZE)) })
    }
    pub fn iter(&self) -> impl Iterator<Item = V::Out> + '_ {
        (0..self.len()).filter_map(move |i| self.get(i))
    }
    pub fn to_vec(&self) -> Vec<V::Out> {
        self.iter().collect()
    }
    /// Address of the vector object itself (null if unresolved).
    pub fn as_ptr(&self) -> *mut c_void {
        self.base as *mut c_void
    }
}

impl<V: Value> std::fmt::Debug for UtlVector<V>
where
    V::Out: std::fmt::Debug,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// View of a fixed-size array field (`T m_x[N]`).
pub struct Array<V> {
    base: *mut u8,
    len: usize,
    owner: Option<(NonNull<c_void>, &'static Field)>,
    _p: PhantomData<V>,
}

impl<V> Clone for Array<V> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<V> Copy for Array<V> {}

impl<V: Value> Array<V> {
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn get(&self, i: usize) -> Option<V::Out> {
        (i < self.len).then(|| unsafe { V::read(self.base.add(i * V::SIZE)) })
    }
    pub fn iter(&self) -> impl Iterator<Item = V::Out> + '_ {
        (0..self.len).filter_map(move |i| self.get(i))
    }
    pub fn to_vec(&self) -> Vec<V::Out> {
        self.iter().collect()
    }
    pub fn as_ptr(&self) -> *mut c_void {
        self.base as *mut c_void
    }
}

impl<V: WriteValue> Array<V> {
    /// Writes element `i` (notifying the network state on entity classes).
    pub fn set(&self, i: usize, v: V::In) -> bool {
        if i >= self.len {
            return false;
        }
        unsafe { V::write(self.base.add(i * V::SIZE), v) };
        if let Some((obj, f)) = self.owner {
            notify(obj, f);
        }
        true
    }
}

impl<V: Value> std::fmt::Debug for Array<V>
where
    V::Out: std::fmt::Debug,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// `m_Size` of a CUtlVector-like object at `base` (layout `{ int m_Size;
/// T *m_pMemory; int m_nAllocationCount; ... }`), or 0 if null, negative,
/// larger than `m_nAllocationCount`, or without memory.
fn utl_len(base: *mut u8) -> usize {
    if base.is_null() {
        return 0;
    }
    let n = unsafe { std::ptr::read_unaligned(base as *const i32) };
    let data = unsafe { std::ptr::read_unaligned(base.add(8) as *const *const u8) };
    let alloc = unsafe { std::ptr::read_unaligned(base.add(16) as *const i32) };
    if n <= 0 || data.is_null() || n > alloc {
        return 0;
    }
    n as usize
}

// ---------------------------------------------------------------------------
// Collections of embedded structs (element stride = class size at runtime)
// ---------------------------------------------------------------------------

#[doc(hidden)]
#[inline]
pub fn struct_vector<T: SchemaClass>(obj: NonNull<c_void>, t: &'static [Field], i: usize) -> StructVector<T> {
    match (field_addr(obj, &t[i]), T::class_size()) {
        (Some(base), Some(stride)) => StructVector { base, stride, _p: PhantomData },
        _ => StructVector { base: std::ptr::null_mut(), stride: 0, _p: PhantomData },
    }
}

#[doc(hidden)]
#[inline]
pub fn struct_array<T: SchemaClass>(obj: NonNull<c_void>, t: &'static [Field], i: usize, len: usize) -> StructArray<T> {
    match (field_addr(obj, &t[i]), T::class_size()) {
        (Some(base), Some(stride)) => StructArray { base, len, stride, _p: PhantomData },
        _ => StructArray { base: std::ptr::null_mut(), len: 0, stride: 0, _p: PhantomData },
    }
}

/// View of a vector of embedded structs (`CUtlVector<T>`,
/// `CNetworkUtlVectorBase<T>`, `CUtlVectorEmbeddedNetworkVar<T>`, ...): each
/// element is a wrapper pointing into the vector's memory, `class_size(T)`
/// bytes apart (resolved at runtime). Read-only structure; element fields can
/// be written through the wrappers (without network notification).
///
/// Empty if the field or the class size can't be resolved. Only valid during
/// the current handler call, and elements move when the vector grows.
pub struct StructVector<T> {
    base: *mut u8,
    stride: usize,
    _p: PhantomData<T>,
}

impl<T> Clone for StructVector<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for StructVector<T> {}

impl<T: SchemaClass> StructVector<T> {
    pub fn len(&self) -> usize {
        if self.stride == 0 { 0 } else { utl_len(self.base) }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn get(&self, i: usize) -> Option<T> {
        if i >= self.len() {
            return None;
        }
        let data = unsafe { std::ptr::read_unaligned(self.base.add(8) as *const *mut u8) };
        NonNull::new(unsafe { data.add(i * self.stride) } as *mut c_void).map(|p| unsafe { T::from_nonnull(p) })
    }
    pub fn iter(&self) -> impl Iterator<Item = T> + '_ {
        (0..self.len()).filter_map(move |i| self.get(i))
    }
    pub fn to_vec(&self) -> Vec<T> {
        self.iter().collect()
    }
    /// Distance between elements (the element class's runtime size; 0 if unresolved).
    pub fn stride(&self) -> usize {
        self.stride
    }
    /// Address of the vector object itself (null if unresolved).
    pub fn as_ptr(&self) -> *mut c_void {
        self.base as *mut c_void
    }
}

impl<T: SchemaClass + std::fmt::Debug> std::fmt::Debug for StructVector<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// View of a fixed-size array of embedded structs (`T m_x[N]`), stride =
/// `class_size(T)` at runtime. Empty if the field or the size can't be resolved.
pub struct StructArray<T> {
    base: *mut u8,
    len: usize,
    stride: usize,
    _p: PhantomData<T>,
}

impl<T> Clone for StructArray<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for StructArray<T> {}

impl<T: SchemaClass> StructArray<T> {
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn get(&self, i: usize) -> Option<T> {
        if i >= self.len {
            return None;
        }
        NonNull::new(unsafe { self.base.add(i * self.stride) } as *mut c_void).map(|p| unsafe { T::from_nonnull(p) })
    }
    pub fn iter(&self) -> impl Iterator<Item = T> + '_ {
        (0..self.len).filter_map(move |i| self.get(i))
    }
    pub fn to_vec(&self) -> Vec<T> {
        self.iter().collect()
    }
    pub fn stride(&self) -> usize {
        self.stride
    }
    pub fn as_ptr(&self) -> *mut c_void {
        self.base as *mut c_void
    }
}

impl<T: SchemaClass + std::fmt::Debug> std::fmt::Debug for StructArray<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

// ---------------------------------------------------------------------------
// Generated-code macros
// ---------------------------------------------------------------------------

/// Enum newtype support: `Pod`, conversions and a `Debug` that prints the
/// constant's name.
macro_rules! enum_impls {
    ($name:ident, $repr:ty, [$(($v:expr, $s:literal)),* $(,)?]) => {
        unsafe impl Pod for $name {}
        impl $name {
            /// Known `(value, name)` pairs.
            pub const VARIANTS: &'static [(i64, &'static str)] = &[$(($v, $s)),*];
            /// Name of this value's constant, if it has one.
            #[inline]
            pub fn name(&self) -> Option<&'static str> {
                enum_name(self.0 as i64, Self::VARIANTS)
            }
        }
        impl From<$repr> for $name {
            #[inline]
            fn from(v: $repr) -> Self {
                $name(v)
            }
        }
        impl std::fmt::Debug for $name {
            #[inline]
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                fmt_enum(f, stringify!($name), self.0 as i64, Self::VARIANTS)
            }
        }
    };
}

#[doc(hidden)]
pub fn enum_name(v: i64, variants: &'static [(i64, &'static str)]) -> Option<&'static str> {
    variants.iter().find(|(x, _)| *x == v).map(|(_, s)| *s)
}

#[doc(hidden)]
pub fn fmt_enum(f: &mut std::fmt::Formatter<'_>, ty: &str, v: i64, variants: &'static [(i64, &'static str)]) -> std::fmt::Result {
    match enum_name(v, variants) {
        Some(s) => write!(f, "{ty}::{s}"),
        None => write!(f, "{ty}({v})"),
    }
}

#[doc(hidden)]
pub fn fmt_class(f: &mut std::fmt::Formatter<'_>, class: &str, p: NonNull<c_void>) -> std::fmt::Result {
    write!(f, "{class}({p:p})")
}

/// Schema class wrapper: `class!(#[doc] Name, "SchemaName" [, Base])`.
macro_rules! class {
    ($(#[$m:meta])* $name:ident, $cname:literal) => {
        $(#[$m])*
        #[repr(transparent)]
        #[derive(Clone, Copy, PartialEq)]
        pub struct $name(::std::ptr::NonNull<::std::ffi::c_void>);
        unsafe impl SchemaClass for $name {
            const CLASS_NAME: &'static str = $cname;
        }
        impl ::std::fmt::Debug for $name {
            #[inline]
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                fmt_class(f, $cname, self.0)
            }
        }
    };
    ($(#[$m:meta])* $name:ident, $cname:literal, $base:ident) => {
        class!($(#[$m])* $name, $cname);
        impl ::std::ops::Deref for $name {
            type Target = $base;
            #[inline]
            fn deref(&self) -> &$base {
                // Both are #[repr(transparent)] over the same pointer; the
                // first base class lives at offset 0.
                unsafe { &*(self as *const $name as *const $base) }
            }
        }
    };
}

/// Marks an entity class.
macro_rules! entity_class {
    ($name:ident) => {
        unsafe impl EntityClass for $name {}
    };
}

// ---------------------------------------------------------------------------
// Bridges to the hand-written SDK types
// ---------------------------------------------------------------------------

use super::classes::{CBasePlayerPawn, CCSPlayerController, CCSPlayerPawn};

/// Any pawn (player or observer) is a `CBasePlayerPawn`.
impl From<crate::entity::Pawn> for CBasePlayerPawn {
    #[inline]
    fn from(p: crate::entity::Pawn) -> Self {
        unsafe { CBasePlayerPawn::from_entity(p.0) }
    }
}

/// Checked: the pawn must be a `player` (not e.g. an `observer` pawn, which
/// `Event::pawn` can return). `Player::pawn()` always is.
impl TryFrom<crate::entity::Pawn> for CCSPlayerPawn {
    type Error = crate::Error;
    #[inline]
    fn try_from(p: crate::entity::Pawn) -> crate::Result<Self> {
        let class = p.0.classname();
        if class == "player" {
            Ok(unsafe { CCSPlayerPawn::from_entity(p.0) })
        } else {
            Err(crate::Error::msg(format!("entity '{class}' is not a CCSPlayerPawn")))
        }
    }
}

impl From<CCSPlayerPawn> for crate::entity::Pawn {
    #[inline]
    fn from(p: CCSPlayerPawn) -> Self {
        crate::entity::Pawn(p.into())
    }
}

/// Player controllers are always `CCSPlayerController` in CS2.
impl From<crate::entity::Controller> for CCSPlayerController {
    #[inline]
    fn from(c: crate::entity::Controller) -> Self {
        unsafe { CCSPlayerController::from_entity(c.0) }
    }
}

impl From<CCSPlayerController> for crate::entity::Controller {
    #[inline]
    fn from(c: CCSPlayerController) -> Self {
        crate::entity::Controller(c.into())
    }
}
