/// Access to the host system entropy source.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct SystemEntropy;

impl SystemEntropy {
    /// Fills the complete destination from the host entropy source.
    pub fn fill(self, destination: &mut [u8]) -> Result<(), SystemEntropyError> {
        getrandom::fill(destination).map_err(SystemEntropyError)
    }
}

/// Failure to obtain bytes from the host system entropy source, with the host's reason.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SystemEntropyError(pub getrandom::Error);

#[cfg(test)]
mod tests {
    use super::SystemEntropy;

    #[test]
    fn system_entropy_accepts_empty_and_nonempty_destinations() {
        SystemEntropy
            .fill(&mut [])
            .unwrap_or_else(|error| panic!("empty entropy request must succeed: {error:?}"));

        let mut bytes = [0_u8; 32];

        SystemEntropy
            .fill(&mut bytes)
            .unwrap_or_else(|error| panic!("host entropy must be available: {error:?}"));
    }
}
