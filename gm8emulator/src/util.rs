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

impl<T: Default + Clone> Default for Shared<T> {
    fn default() -> Self {
        Self::new(T::default())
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
}
