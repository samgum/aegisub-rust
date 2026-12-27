//! 2D mathematical vector used across splines and visual typesetting tools.
//!
//! Faithful port of upstream `src/vector2d.h` and `src/vector2d.cpp`.

use std::fmt;
use std::ops::{Add, AddAssign, Div, DivAssign, Mul, MulAssign, Neg, Sub, SubAssign};

use serde::{Deserialize, Serialize};

/// Format a floating-point value with up to `precision` fractional digits,
/// stripping trailing zeroes and trailing decimal points (matching Aegisub `float_to_string`).
pub fn float_to_string(value: f32, precision: usize) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    let formatted = format!("{value:.precision$}");
    let trimmed = if formatted.contains('.') {
        let s = formatted.trim_end_matches('0').trim_end_matches('.');
        if s.is_empty() {
            "0"
        } else {
            s
        }
    } else {
        formatted.as_str()
    };
    if trimmed == "-0" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

/// 2D vector with an explicit invalid sentinel (`Vector2D::INVALID`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Vector2D {
    pub x: f32,
    pub y: f32,
}

impl Vector2D {
    /// Sentinel value representing an unset / invalid 2D position.
    pub const INVALID: Self = Self {
        x: f32::MIN,
        y: f32::MIN,
    };

    /// Zero vector `(0.0, 0.0)`.
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    /// Construct a new `Vector2D`.
    #[inline]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    /// Construct a unit vector from an angle in radians using ASS screen coordinates
    /// (`cos(-angle), sin(-angle)`).
    #[inline]
    pub fn from_angle(angle: f32) -> Self {
        Self {
            x: (-angle).cos(),
            y: (-angle).sin(),
        }
    }

    /// Returns `true` if this vector is not the [`Self::INVALID`] sentinel and both
    /// coordinates are finite.
    #[inline]
    pub fn is_valid(self) -> bool {
        self != Self::INVALID && self.x.is_finite() && self.y.is_finite()
    }

    /// Euclidean length (`sqrt(x^2 + y^2)`).
    #[inline]
    pub fn len(self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }

    /// Squared Euclidean length (`x^2 + y^2`).
    #[inline]
    pub fn square_len(self) -> f32 {
        self.x * self.x + self.y * self.y
    }

    /// Angle in radians (`atan2(y, x)`).
    #[inline]
    pub fn angle(self) -> f32 {
        self.y.atan2(self.x)
    }

    /// Unit vector in the same direction, or `(0, 0)` if zero-length.
    #[inline]
    pub fn unit(self) -> Self {
        let l = self.len();
        if l == 0.0 {
            Self::ZERO
        } else {
            self / l
        }
    }

    /// Constrain the vector to the dominant axis (zeroing out the smaller magnitude axis).
    #[inline]
    pub fn single_axis(self) -> Self {
        if self.x.abs() < self.y.abs() {
            Self::new(0.0, self.y)
        } else {
            Self::new(self.x, 0.0)
        }
    }

    /// Perpendicular vector `(-y, x)`.
    #[inline]
    pub const fn perpendicular(self) -> Self {
        Self::new(-self.y, self.x)
    }

    /// Component-wise maximum.
    #[inline]
    pub fn max(self, other: Self) -> Self {
        Self::new(self.x.max(other.x), self.y.max(other.y))
    }

    /// Component-wise minimum.
    #[inline]
    pub fn min(self, other: Self) -> Self {
        Self::new(self.x.min(other.x), self.y.min(other.y))
    }

    /// Round each component to the nearest multiple of `step`.
    #[inline]
    pub fn round(self, step: f32) -> Self {
        if step == 0.0 {
            return self;
        }
        Self::new(
            (self.x / step + 0.5).floor() * step,
            (self.y / step + 0.5).floor() * step,
        )
    }

    /// 2D cross product (`x * other.y - y * other.x`).
    #[inline]
    pub fn cross(self, other: Self) -> f32 {
        self.x * other.y - self.y * other.x
    }

    /// 2D dot product (`x * other.x + y * other.y`).
    #[inline]
    pub fn dot(self, other: Self) -> f32 {
        self.x * other.x + self.y * other.y
    }

    /// Format as `"x<sep>y"` with up to `precision` fractional digits.
    pub fn str_fmt(self, sep: char, precision: usize) -> String {
        format!(
            "{}{}{}",
            float_to_string(self.x, precision),
            sep,
            float_to_string(self.y, precision)
        )
    }

    /// Format as `"(x<sep>y)"` with precision 2 (standard ASS coordinate tag format).
    pub fn p_str(self, sep: char) -> String {
        format!("({})", self.str_fmt(sep, 2))
    }

    /// Format as `"ix<sep>iy"` truncating components to integers.
    pub fn d_str(self, sep: char) -> String {
        format!("{}{}{}", self.x as i32, sep, self.y as i32)
    }
}

impl Default for Vector2D {
    fn default() -> Self {
        Self::INVALID
    }
}

impl fmt::Display for Vector2D {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.str_fmt(',', 2))
    }
}

impl Neg for Vector2D {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self {
        Self::new(-self.x, -self.y)
    }
}

impl Add for Vector2D {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        Self::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl Sub for Vector2D {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.x - rhs.x, self.y - rhs.y)
    }
}

impl Mul for Vector2D {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: Self) -> Self {
        Self::new(self.x * rhs.x, self.y * rhs.y)
    }
}

impl Div for Vector2D {
    type Output = Self;
    #[inline]
    fn div(self, rhs: Self) -> Self {
        Self::new(self.x / rhs.x, self.y / rhs.y)
    }
}

impl Add<f32> for Vector2D {
    type Output = Self;
    #[inline]
    fn add(self, rhs: f32) -> Self {
        Self::new(self.x + rhs, self.y + rhs)
    }
}

impl Sub<f32> for Vector2D {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: f32) -> Self {
        Self::new(self.x - rhs, self.y - rhs)
    }
}

impl Mul<f32> for Vector2D {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: f32) -> Self {
        Self::new(self.x * rhs, self.y * rhs)
    }
}

impl Div<f32> for Vector2D {
    type Output = Self;
    #[inline]
    fn div(self, rhs: f32) -> Self {
        Self::new(self.x / rhs, self.y / rhs)
    }
}

impl Add<Vector2D> for f32 {
    type Output = Vector2D;
    #[inline]
    fn add(self, rhs: Vector2D) -> Vector2D {
        Vector2D::new(self + rhs.x, self + rhs.y)
    }
}

impl Sub<Vector2D> for f32 {
    type Output = Vector2D;
    #[inline]
    fn sub(self, rhs: Vector2D) -> Vector2D {
        Vector2D::new(self - rhs.x, self - rhs.y)
    }
}

impl Mul<Vector2D> for f32 {
    type Output = Vector2D;
    #[inline]
    fn mul(self, rhs: Vector2D) -> Vector2D {
        Vector2D::new(self * rhs.x, self * rhs.y)
    }
}

impl Div<Vector2D> for f32 {
    type Output = Vector2D;
    #[inline]
    fn div(self, rhs: Vector2D) -> Vector2D {
        Vector2D::new(self / rhs.x, self / rhs.y)
    }
}

impl AddAssign for Vector2D {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        self.x += rhs.x;
        self.y += rhs.y;
    }
}

impl SubAssign for Vector2D {
    #[inline]
    fn sub_assign(&mut self, rhs: Self) {
        self.x -= rhs.x;
        self.y -= rhs.y;
    }
}

impl MulAssign<f32> for Vector2D {
    #[inline]
    fn mul_assign(&mut self, rhs: f32) {
        self.x *= rhs;
        self.y *= rhs;
    }
}

impl DivAssign<f32> for Vector2D {
    #[inline]
    fn div_assign(&mut self, rhs: f32) {
        self.x /= rhs;
        self.y /= rhs;
    }
}
