pub(crate) mod packed_file;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{
    ops::{Deref, DerefMut},
    rc::Rc,
};

/// Copy-on-write shared wrapper around large state structures so snapshots clone in O(1).
#[derive(Clone, Debug)]
pub struct Shared<T: Clone>(Rc<T>);

impl<T: Clone> Shared<T> {
    pub fn new(value: T) -> Self {
        Self(Rc::new(value))
    }

    pub fn into_inner(self) -> T {
        Rc::try_unwrap(self.0).unwrap_or_else(|rc| (*rc).clone())
    }

    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        Rc::ptr_eq(&a.0, &b.0)
    }
}

impl<T: Clone> Deref for Shared<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T: Clone> DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        Rc::make_mut(&mut self.0)
    }
}

impl<T: Clone> AsRef<T> for Shared<T> {
    fn as_ref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone + Serialize> Serialize for Shared<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        (**self).serialize(serializer)
    }
}

impl<'de, T: Clone + Deserialize<'de>> Deserialize<'de> for Shared<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Shared::new)
    }
}

impl<T: Default + Clone> Default for Shared<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

/// Ensures a Win32 `ramen` window handle is synchronously destroyed before the owning
/// `ramen::window::Window` frees its `WindowState` (`GWL_USERDATA`).
///
/// Drop order invariant: drop `Renderer` first (while the HWND is valid for WGL teardown),
/// then drop `WindowDropGuard` (which synchronously sends `RAMEN_WM_DROP` so Win32 runs
/// `DestroyWindow` and drains `WM_KILLFOCUS` / `WM_SHOWWINDOW` / `WM_DESTROY`), and only
/// then drop `ramen::window::Window` and `ramen::connection::Connection`.
pub struct WindowDropGuard {
    #[cfg(target_os = "windows")]
    hwnd: *mut std::ffi::c_void,
}

impl WindowDropGuard {
    pub fn new(window: &ramen::window::Window) -> Self {
        Self {
            #[cfg(target_os = "windows")]
            hwnd: window.hwnd().cast::<std::ffi::c_void>(),
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for WindowDropGuard {
    fn drop(&mut self) {
        const WM_USER: u32 = 0x0400;
        const RAMEN_WM_DROP: u32 = WM_USER + 1;
        #[link(name = "user32")]
        extern "system" {
            fn IsWindow(hwnd: *mut std::ffi::c_void) -> i32;
            fn SendMessageW(hwnd: *mut std::ffi::c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
        }
        unsafe {
            if !self.hwnd.is_null() && IsWindow(self.hwnd) != 0 {
                let _ = SendMessageW(self.hwnd, RAMEN_WM_DROP, 0, 0);
            }
        }
    }
}

/// Converts BGRA pixeldata to RGBA pixeldata in-place.
pub fn bgra2rgba(data: &mut [u8]) {
    assert_eq!(data.len() % 4, 0);
    data.chunks_exact_mut(4).for_each(|chunk| chunk.swap(0, 2));
}

/// Converts RGBA pixeldata to BGRA pixeldata in-place.
pub use bgra2rgba as rgba2bgra;

// Helper fn: rotate mutable x and y around a center point, given sin and cos of the angle to rotate by
pub fn rotate_around(x: &mut f64, y: &mut f64, center_x: f64, center_y: f64, sin: f64, cos: f64) {
    *x -= center_x;
    *y -= center_y;
    rotate_around_center(x, y, sin, cos);
    *x += center_x;
    *y += center_y;
}

pub fn rotate_around_center(x: &mut f64, y: &mut f64, sin: f64, cos: f64) {
    let x_new = (*x * cos) - (*y * sin);
    let y_new = (*x * sin) + (*y * cos);
    *x = x_new;
    *y = y_new;
}

#[cfg(test)]
mod tests {
    use super::{bgra2rgba, rgba2bgra, Shared};

    #[test]
    fn bgra_rgba() {
        let bgra_pixels = [0u8, 1, 54, 242, 192, 24, 65, 6, 35, 98, 4, 20];
        let rgba_pixels = [54u8, 1, 0, 242, 65, 24, 192, 6, 4, 98, 35, 20];
        let mut cool_pixels = bgra_pixels.to_vec();

        bgra2rgba(&mut cool_pixels);
        assert_eq!(cool_pixels, rgba_pixels);
        rgba2bgra(&mut cool_pixels);
        assert_eq!(cool_pixels, bgra_pixels);
    }

    #[test]
    fn shared_cow_preserves_snapshot_on_mutation() {
        let mut live = Shared::new(vec![10, 20, 30]);
        let snapshot = live.clone();
        assert!(Shared::ptr_eq(&live, &snapshot));

        live.push(40);
        assert!(!Shared::ptr_eq(&live, &snapshot));
        assert_eq!(live.as_slice(), &[10, 20, 30, 40]);
        assert_eq!(snapshot.as_slice(), &[10, 20, 30]);

        assert_eq!(snapshot.into_inner(), vec![10, 20, 30]);
    }

    #[test]
    fn shared_bincode_matches_box_vec_format() {
        #[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
        struct DummyAsset {
            id: i32,
            name: String,
            data: Vec<u8>,
        }
        let boxed: Vec<Option<Box<DummyAsset>>> = vec![
            Some(Box::new(DummyAsset { id: 1, name: "a".into(), data: vec![1, 2, 3] })),
            None,
            Some(Box::new(DummyAsset { id: 3, name: "bc".into(), data: vec![4, 5] })),
        ];
        let shared: Shared<Vec<Option<Shared<DummyAsset>>>> = Shared::new(vec![
            Some(Shared::new(DummyAsset { id: 1, name: "a".into(), data: vec![1, 2, 3] })),
            None,
            Some(Shared::new(DummyAsset { id: 3, name: "bc".into(), data: vec![4, 5] })),
        ]);
        let boxed_bytes = bincode::serialize(&boxed).unwrap();
        let shared_bytes = bincode::serialize(&shared).unwrap();
        assert_eq!(boxed_bytes, shared_bytes);

        let decoded_shared: Shared<Vec<Option<Shared<DummyAsset>>>> = bincode::deserialize(&boxed_bytes).unwrap();
        assert_eq!(decoded_shared.len(), boxed.len());
        assert_eq!(decoded_shared[0].as_deref(), boxed[0].as_deref());
        assert!(decoded_shared[1].is_none());
        assert_eq!(decoded_shared[2].as_deref(), boxed[2].as_deref());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn window_drop_guard_destroys_hwnd_synchronously_before_window_drop() {
        #[link(name = "user32")]
        extern "system" {
            fn IsWindow(hwnd: *mut std::ffi::c_void) -> i32;
        }
        for _ in 0..15 {
            let connection = ramen::connection::Connection::new().expect("connection");
            let window = connection
                .builder()
                .class_name("OpenGMKTestDropGuard")
                .visible(true)
                .size((160, 120))
                .title("Drop Guard Test")
                .build()
                .expect("window");
            let hwnd = window.hwnd().cast::<std::ffi::c_void>();
            let guard = super::WindowDropGuard::new(&window);
            assert_ne!(unsafe { IsWindow(hwnd) }, 0);
            window.set_visible(false);
            drop(guard);
            assert_eq!(unsafe { IsWindow(hwnd) }, 0);
            drop(window);
            drop(connection);
        }
    }
}
