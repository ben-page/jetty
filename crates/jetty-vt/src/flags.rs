//! `flags!`: bit-set newtypes without a dependency.

/// Declares a bit-set newtype over an unsigned integer.
///
/// The type gets one associated constant per flag, `empty`, `bits`, `from_bits_truncate` (masks to the defined
/// bits), `contains`, `union`, `is_empty`, `difference`, `BitOr`, `BitOrAssign`, `Default` (empty) and a `Debug`
/// that names the set bits.
macro_rules! flags {
    (
        $(#[$meta:meta])*
        $vis:vis struct $name:ident($repr:ty) {
            $($(#[$flag_meta:meta])* $flag:ident = $value:expr),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
        $vis struct $name($repr);

        #[allow(dead_code, reason = "a flag set uses only the methods its callers need")]
        impl $name {
            $($(#[$flag_meta])* pub const $flag: Self = Self($value);)+

            const ALL_BITS: $repr = 0 $(| $value)+;

            /// The set with no flags.
            #[must_use]
            pub const fn empty() -> Self {
                Self(0)
            }

            /// The raw bits.
            #[must_use]
            pub const fn bits(self) -> $repr {
                self.0
            }

            /// The set of `bits` restricted to the defined flags.
            #[must_use]
            pub const fn from_bits_truncate(bits: $repr) -> Self {
                Self(bits & Self::ALL_BITS)
            }

            /// Whether every flag of `other` is in the set.
            #[must_use]
            pub const fn contains(self, other: Self) -> bool {
                self.0 & other.0 == other.0
            }

            /// The flags in either set.
            #[must_use]
            pub const fn union(self, other: Self) -> Self {
                Self(self.0 | other.0)
            }

            /// The flags of the set that are not in `other`.
            #[must_use]
            pub const fn difference(self, other: Self) -> Self {
                Self(self.0 & !other.0)
            }

            /// Whether no flag is set.
            #[must_use]
            pub const fn is_empty(self) -> bool {
                self.0 == 0
            }
        }

        impl ::core::ops::BitOr for $name {
            type Output = Self;

            fn bitor(self, rhs: Self) -> Self {
                self.union(rhs)
            }
        }

        impl ::core::ops::BitOrAssign for $name {
            fn bitor_assign(&mut self, rhs: Self) {
                *self = self.union(rhs);
            }
        }

        impl ::core::fmt::Debug for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                write!(f, "{}(", stringify!($name))?;
                let mut first = true;
                $(
                    if self.contains(Self::$flag) {
                        if !first {
                            f.write_str(" | ")?;
                        }
                        first = false;
                        f.write_str(stringify!($flag))?;
                    }
                )+
                if first {
                    f.write_str("empty")?;
                }
                f.write_str(")")
            }
        }
    };
}

#[cfg(test)]
mod tests {
    flags! {
        struct T(u8) { A = 1, B = 2 }
    }

    #[test]
    fn flags_combine_contain_and_truncate() {
        assert!((T::A | T::B).contains(T::A));
        assert!(!T::A.contains(T::B));
        assert_eq!(T::from_bits_truncate(0xFF).bits(), 3);
        assert!(T::empty().is_empty());
        assert_eq!((T::A | T::B).difference(T::A), T::B);
        let debug = format!("{:?}", T::A | T::B);
        assert!(debug.contains('A') && debug.contains('B'), "{debug}");
        assert_eq!(format!("{:?}", T::empty()), "T(empty)");
    }
}
