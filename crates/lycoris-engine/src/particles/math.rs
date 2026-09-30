use super::{Matrix, Vector};

/// A `mathfunc.cpp` routine this port evaluates with host arithmetic instead of
/// the engine's own polynomial.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Approximation {
    FastExp,

    FastTan,
}

impl Approximation {
    pub fn name(self) -> &'static str {
        match self {
            Self::FastExp => "exponential",
            Self::FastTan => "tangent",
        }
    }
}

pub const PI: f32 = f32::from_bits(0x4049_0fdb);

pub const HALF_PI: f32 = f32::from_bits(0x3fc9_0fdb);

pub const HUNDREDTH: f32 = f32::from_bits(0x3c23_d70a);

fn sine_reduced(input: f32) -> f32 {
    let quotient = input * f32::from_bits(0x3ea2_f983);
    if !quotient.is_finite() || !(-2147483648.0..2147483648.0).contains(&quotient) {
        return 0.0;
    }
    let integer = quotient as i32;
    let reduced = input - (integer as f32) * PI;
    let square = reduced * reduced;
    let mut value = square * f32::from_bits(0x3638_ef1b) + f32::from_bits(0xb950_0d01);
    for bits in [0x3c08_8889, 0xbe2a_aaab, 0x3f80_0000] {
        value = value * square + f32::from_bits(bits);
    }
    let signed = reduced * if integer & 1 == 0 { 1.0 } else { -1.0 };
    value * signed
}

pub fn fast_sincos(angle: f32) -> [f32; 2] {
    [sine_reduced(HALF_PI - angle), sine_reduced(angle)]
}

pub fn shaped(unit: f32, falloff: f32) -> f32 {
    if falloff == 0.0 {
        unit
    } else {
        1.0 - (-falloff * unit * unit).exp()
    }
}

pub fn transform(vector: Vector, matrix: &Matrix) -> Vector {
    let mut out = [0.0f32; 4];
    for lane in 0..4 {
        out[lane] = vector[0] * matrix[0][lane]
            + vector[1] * matrix[1][lane]
            + vector[2] * matrix[2][lane]
            + vector[3] * matrix[3][lane];
    }
    out
}

pub fn rotate(vector: Vector, matrix: &Matrix) -> Vector {
    transform([vector[0], vector[1], vector[2], 0.0], matrix)
}

pub const IDENTITY: Matrix = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

#[must_use]
pub fn transpose(matrix: &Matrix) -> Matrix {
    std::array::from_fn(|row| std::array::from_fn(|column| matrix[column][row]))
}

#[must_use]
pub fn inverse_rotate(matrix: &Matrix) -> Matrix {
    let mut result = IDENTITY;
    for row in 0..3 {
        for column in 0..3 {
            result[row][column] = matrix[column][row];
        }
    }
    for column in 0..3 {
        let mut translation = matrix[3][0] * matrix[column][0];
        translation += matrix[3][1] * matrix[column][1];
        translation += matrix[3][2] * matrix[column][2];
        result[3][column] = -translation;
    }
    result
}

pub fn normalize3(vector: Vector) -> Vector {
    let length = (vector[0] * vector[0] + vector[1] * vector[1] + vector[2] * vector[2]).sqrt();
    if length == 0.0 {
        return [0.0; 4];
    }
    [
        vector[0] / length,
        vector[1] / length,
        vector[2] / length,
        vector[3],
    ]
}
