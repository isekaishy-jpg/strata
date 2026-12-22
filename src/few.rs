//! A list of numbers that is nearly always short: the first `N` are held in place, and memory is asked
//! for only past them. Where a block goes on to, what goes to a block, what an instruction reads.

#[derive(Clone, Debug)]
pub struct Few<const N: usize = 2> {
    len: usize,
    held: [usize; N],
    /// All of them, once there are more than `N`.
    more: Vec<usize>,
}

impl<const N: usize> Default for Few<N> {
    fn default() -> Self {
        Few { len: 0, held: [0; N], more: Vec::new() }
    }
}

impl<const N: usize> Few<N> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, v: usize) {
        if self.len < N {
            self.held[self.len] = v;
        } else {
            if self.len == N {
                self.more.extend_from_slice(&self.held);
            }
            self.more.push(v);
        }
        self.len += 1;
    }

    pub fn clear(&mut self) {
        self.len = 0;
        self.more.clear();
    }

    /// As a set's: whether it was not there.
    pub fn insert(&mut self, v: usize) -> bool {
        let new = !self.contains(&v);
        if new {
            self.push(v);
        }
        new
    }

    /// As a set's: whether it was there. What is left keeps no order.
    pub fn remove(&mut self, v: &usize) -> bool {
        let Some(at) = self.iter().position(|x| x == v) else { return false };
        let last = self[self.len - 1];
        if self.len > N {
            self.more[at] = last;
            self.more.pop();
            if self.len == N + 1 {
                self.held.copy_from_slice(&self.more);
                self.more.clear();
            }
        } else {
            self.held[at] = last;
        }
        self.len -= 1;
        true
    }
}

impl<const N: usize> std::ops::Deref for Few<N> {
    type Target = [usize];
    fn deref(&self) -> &[usize] {
        if self.len > N { &self.more } else { &self.held[..self.len] }
    }
}

impl<const N: usize> Extend<usize> for Few<N> {
    fn extend<I: IntoIterator<Item = usize>>(&mut self, all: I) {
        for v in all {
            self.push(v);
        }
    }
}

impl<const N: usize> FromIterator<usize> for Few<N> {
    fn from_iter<I: IntoIterator<Item = usize>>(all: I) -> Self {
        let mut few = Self::default();
        few.extend(all);
        few
    }
}

impl<const N: usize> IntoIterator for Few<N> {
    type Item = usize;
    type IntoIter = Each<N>;
    fn into_iter(self) -> Each<N> {
        Each { few: self, at: 0 }
    }
}

impl<'a, const N: usize> IntoIterator for &'a Few<N> {
    type Item = &'a usize;
    type IntoIter = std::slice::Iter<'a, usize>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

pub struct Each<const N: usize> {
    few: Few<N>,
    at: usize,
}

impl<const N: usize> Iterator for Each<N> {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        let v = self.few.get(self.at).copied();
        self.at += 1;
        v
    }
}

#[cfg(test)]
mod tests {
    use super::Few;

    /// Against a `Vec` doing the same, past the number held in place and back.
    #[test]
    fn a_few_is_a_list() {
        let mut state = 7u64;
        for _ in 0..2000 {
            let (mut few, mut list) = (Few::<3>::new(), Vec::new());
            for _ in 0..20 {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let v = (state >> 40) as usize % 9;
                match (state >> 33) % 8 {
                    0..=3 => (few.push(v), list.push(v)).0,
                    4 | 5 => {
                        let new = !list.contains(&v);
                        if new {
                            list.push(v);
                        }
                        assert_eq!(few.insert(v), new);
                    }
                    6 => {
                        let at = list.iter().position(|&x| x == v);
                        if let Some(at) = at {
                            list.swap_remove(at);
                        }
                        assert_eq!(few.remove(&v), at.is_some());
                    }
                    _ if v == 0 => (few.clear(), list.clear()).0,
                    _ => {}
                }
                assert_eq!(&few[..], &list[..]);
                assert!(few.clone().into_iter().eq(list.iter().copied()));
            }
        }
    }
}
