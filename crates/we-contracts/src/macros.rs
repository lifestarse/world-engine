//! Crate-local macros: closed scales and validated key strings.

/// A closed scale: a unit-only enum with stable snake_case keys, ordered by declaration.
///
/// Generates serde (by key), 'ALL', 'key()', 'index()', 'from_key()', 'from_index()', Display, FromStr
/// and 'we_core::rng::KeyPart' (scale name + index, so two scales never collide in a key).
macro_rules! scale {
    ($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $v:ident => $k:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
        pub enum $name {
            $($(#[$vm])* #[serde(rename = $k)] $v),+
        }

        impl $name {
            /// Every value, in scale order.
            pub const ALL: &'static [$name] = &[$($name::$v),+];
            /// Name of the scale (used in errors and RNG keys).
            pub const NAME: &'static str = stringify!($name);
            /// Stable serialized key.
            pub const fn key(self) -> &'static str {
                match self { $($name::$v => $k),+ }
            }
            /// Position in the scale (0 = first).
            pub fn index(self) -> usize {
                self as usize
            }
            pub fn from_key(s: &str) -> Option<$name> {
                match s { $($k => Some($name::$v),)+ _ => None }
            }
            pub fn from_index(i: usize) -> Option<$name> {
                Self::ALL.get(i).copied()
            }
        }

        impl ::core::fmt::Display for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str(self.key())
            }
        }

        impl ::core::str::FromStr for $name {
            type Err = $crate::error::ContractError;
            fn from_str(s: &str) -> Result<$name, Self::Err> {
                $name::from_key(s).ok_or_else(|| $crate::error::ContractError::UnknownKey {
                    scale: stringify!($name),
                    key: s.to_string(),
                })
            }
        }

        impl we_core::rng::KeyPart for $name {
            fn absorb(&self, h: &mut we_core::rng::KeyHasher) {
                h.tag(we_core::rng::tag::USER);
                h.str(stringify!($name));
                h.uint(*self as u64);
            }
        }
    };
}

/// A validated key string ('try_from = String'): catalogue keys, fact keys, material keys.
macro_rules! key_type {
    ($(#[$m:meta])* $name:ident, $check:path) => {
        $(#[$m])*
        #[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            /// Validating constructor.
            pub fn new(s: impl Into<String>) -> Result<$name, $crate::error::ContractError> {
                let s = s.into();
                if $check(&s) {
                    Ok($name(s))
                } else {
                    Err($crate::error::ContractError::BadKey { kind: stringify!($name), key: s })
                }
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
            /// Whether the text would be accepted.
            pub fn is_valid(s: &str) -> bool {
                $check(s)
            }
        }

        impl TryFrom<String> for $name {
            type Error = $crate::error::ContractError;
            fn try_from(s: String) -> Result<$name, Self::Error> {
                $name::new(s)
            }
        }
        impl TryFrom<&str> for $name {
            type Error = $crate::error::ContractError;
            fn try_from(s: &str) -> Result<$name, Self::Error> {
                $name::new(s)
            }
        }
        impl From<$name> for String {
            fn from(k: $name) -> String {
                k.0
            }
        }
        impl ::core::str::FromStr for $name {
            type Err = $crate::error::ContractError;
            fn from_str(s: &str) -> Result<$name, Self::Err> {
                $name::new(s)
            }
        }
        impl ::core::fmt::Display for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str(&self.0)
            }
        }
        impl ::core::fmt::Debug for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                write!(f, "{}({:?})", stringify!($name), self.0)
            }
        }
        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }
        impl we_core::rng::KeyPart for $name {
            fn absorb(&self, h: &mut we_core::rng::KeyHasher) {
                h.tag(we_core::rng::tag::USER);
                h.str(stringify!($name));
                h.str(&self.0);
            }
        }
    };
}
