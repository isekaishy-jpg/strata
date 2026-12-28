//! The constants a program's instructions read from memory: each once, in read-only data, found
//! from the instruction's own address.

use crate::quick::HashMap;

/// A constant's number, in the order they were first asked for.
pub type ConstantId = usize;

/// One constant: 4, 8 or 16 bytes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Constant(Vec<u8>);

impl Constant {
    pub fn f64(bits: u64) -> Constant {
        Constant(bits.to_le_bytes().to_vec())
    }

    pub fn f32(bits: u32) -> Constant {
        Constant(bits.to_le_bytes().to_vec())
    }

    /// `bits` in every `f64` of a 128-bit register.
    pub fn f64x2(bits: u64) -> Constant {
        Constant(bits.to_le_bytes().repeat(2))
    }

    /// `bits` in every `f32` of a 128-bit register.
    pub fn f32x4(bits: u32) -> Constant {
        Constant(bits.to_le_bytes().repeat(4))
    }

    /// Which byte of a 16-byte register each comes from.
    pub fn bytes(from: [u8; 16]) -> Constant {
        Constant(from.to_vec())
    }

    /// What it is, for a listing: the number as a float of its size, or its bits.
    pub fn shown(&self) -> String {
        match self.0[..] {
            [a, b, c, d] => format!("{:?}", f32::from_le_bytes([a, b, c, d])),
            [a, b, c, d, e, f, g, h] => format!("{:?}", f64::from_le_bytes([a, b, c, d, e, f, g, h])),
            _ => format!("0x{}", self.0.iter().rev().map(|b| format!("{b:02X}")).collect::<String>()),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Constants {
    list: Vec<Constant>,
    number: HashMap<Constant, ConstantId>,
}

impl Constants {
    /// The number of `c`, which is kept once however often it is asked for.
    pub fn id(&mut self, c: Constant) -> ConstantId {
        if let Some(&id) = self.number.get(&c) {
            return id;
        }
        let id = self.list.len();
        self.number.insert(c.clone(), id);
        self.list.push(c);
        id
    }

    pub fn get(&self, id: ConstantId) -> &Constant {
        &self.list[id]
    }

    /// Add the constants to the end of read-only data, the largest first so that each is at a
    /// multiple of its size with nothing between them. Gives where each one is in `rdata`.
    pub fn place(&self, rdata: &mut Vec<u8>) -> Vec<usize> {
        let mut at = vec![0; self.list.len()];
        for size in [16, 8, 4] {
            for (id, c) in self.list.iter().enumerate().filter(|(_, c)| c.0.len() == size) {
                rdata.resize(rdata.len().next_multiple_of(size), 0);
                at[id] = rdata.len();
                rdata.extend_from_slice(&c.0);
            }
        }
        at
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_constant_is_kept_once_at_a_multiple_of_its_size() {
        let mut all = Constants::default();
        let half = all.id(Constant::f32(0.5f32.to_bits()));
        let one = all.id(Constant::f64(1.0f64.to_bits()));
        let sign = all.id(Constant::f64x2(1 << 63));
        assert_eq!(all.id(Constant::f64(1.0f64.to_bits())), one);
        // The two zeros are two constants: it is the bits that are kept.
        assert_ne!(all.id(Constant::f64(0)), all.id(Constant::f64(1 << 63)));
        let mut rdata = vec![7; 5];
        let at = all.place(&mut rdata);
        assert_eq!((at[sign], at[one], at[half]), (16, 32, 56));
        assert_eq!(rdata.len(), 60);
        assert_eq!(rdata[32..40], 1.0f64.to_bits().to_le_bytes());
        assert_eq!((all.get(half).shown(), all.get(one).shown()), ("0.5".to_string(), "1.0".to_string()));
        assert_eq!(all.get(sign).shown(), "0x80000000000000008000000000000000");
    }
}
