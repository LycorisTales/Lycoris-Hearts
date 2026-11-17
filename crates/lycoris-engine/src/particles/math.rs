use super::{Matrix, Vector};

/// A `mathfunc.cpp` routine this port evaluates with host arithmetic instead of
/// the engine's own polynomial.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Approximation {
    /// Retained for stored snapshots; `fast_expf` is [`fast_exp`] and nothing
    /// pushes this.
    FastExp,
    /// Retained for stored snapshots; `fast_tanf` is [`fast_tan`] and nothing
    /// pushes this.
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

/// `fast_tanf`: the same two polynomial lanes as [`fast_sincos`], then sine
/// divided by cosine.
pub fn fast_tan(angle: f32) -> f32 {
    let [cosine, sine] = fast_sincos(angle);
    sine / cosine
}

/// `fast_expf`: the six-term series 1 + x + x^2/2 + x^3/6 + x^4/24 + x^5/120
/// + x^6/720, summed in the routine's order. It is not `exp`: it parts from it
/// beyond |x| of about 2 and turns negative near x = -4.
pub fn fast_exp(x: f32) -> f32 {
    let square = x * x;
    let cube = square * x;
    let mut sum = 1.0 + x;
    sum += 0.5 * square;
    sum += f32::from_bits(0x3e2a_aaab) * cube;
    sum += f32::from_bits(0x3d2a_aaab) * (square * square);
    sum += f32::from_bits(0x3c08_8889) * (cube * square);
    sum + f32::from_bits(0x3ab6_0b61) * (cube * cube)
}

pub fn shaped(unit: f32, falloff: f32) -> f32 {
    if falloff == 0.0 {
        unit
    } else {
        1.0 - fast_exp(falloff * (-unit * unit))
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

/// Hierarchy inverse used by particle birth frames. Native keeps the rigid
/// transpose path only when all three basis lengths are within its unit-scale
/// tolerance; authored engine scale otherwise requires a general inverse.
pub fn inverse(matrix: &Matrix) -> Matrix {
    let unit_basis = matrix.iter().take(3).all(|axis| {
        let mut square = axis[0] * axis[0] + axis[1] * axis[1];
        square += axis[2] * axis[2];
        (square.sqrt() - 1.0).abs() < 1.0e-6
    });
    if unit_basis {
        return inverse_rotate(matrix);
    }
    // Pivoted elimination and back substitution preserve the full affine
    // frame, including translation, nonuniform scale and inherited shear.
    // Like the native general path, division by a singular pivot is unguarded.
    let mut work = *matrix;
    let mut right = IDENTITY;
    for column in 0..4 {
        let mut pivot = column;
        for row in column + 1..4 {
            if work[row][column].abs() > work[pivot][column].abs() {
                pivot = row;
            }
        }
        work.swap(column, pivot);
        right.swap(column, pivot);
        for row in column + 1..4 {
            let factor = work[row][column] / work[column][column];
            work[row][column] = 0.0;
            for lane in column + 1..4 {
                work[row][lane] -= factor * work[column][lane];
            }
            for lane in 0..4 {
                right[row][lane] -= factor * right[column][lane];
            }
        }
    }
    let mut result = [[0.0; 4]; 4];
    for row in (0..4).rev() {
        for column in 0..4 {
            let mut value = right[row][column];
            for lane in row + 1..4 {
                value -= work[row][lane] * result[lane][column];
            }
            result[row][column] = value / work[row][row];
        }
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

#[cfg(test)]
#[path = "../../tests/unit/particles/math.rs"]
mod tests;
