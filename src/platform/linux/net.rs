//! Downloads. The proxy comes from the usual variables like `https_proxy`.

use crate::lang::tr;
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{io::Read, time::Duration};

/// `progress` gets the number of bytes so far. More than `limit` bytes is an error.
pub fn get(url: &str, limit: u64, mut progress: impl FnMut(u64)) -> Result<Vec<u8>> {
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .user_agent("Gromko")
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(15)))
            .build(),
    );
    let mut response = agent.get(url).call().context(tr!("no connection"))?;
    if !response.status().is_success() {
        bail!(tr!(
            "the server returned error {}",
            response.status().as_u16()
        ));
    }
    let mut reader = response.body_mut().as_reader();
    let (mut bytes, mut part) = (vec![], vec![0; 1 << 16]);
    loop {
        let count = reader
            .read(&mut part)
            .context(tr!("the connection was lost"))?;
        if count == 0 {
            return Ok(bytes);
        }
        bytes.extend_from_slice(&part[..count]);
        ensure!(
            bytes.len() as u64 <= limit,
            tr!("the file is larger than expected")
        );
        progress(bytes.len() as u64);
    }
}

pub fn sha256(bytes: &[u8]) -> Result<String> {
    let hash = Sha256::digest(bytes);
    Ok(hash.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn hash_is_sha256() {
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(super::sha256(b"abc").unwrap(), expected);
    }
}
