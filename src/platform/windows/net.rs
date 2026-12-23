//! Downloads through Windows networking: it takes the proxy and the certificates from the system.

use crate::lang::tr;
use anyhow::{Context, Result, bail, ensure};
use windows::{
    Foundation::Uri,
    Security::Cryptography::{
        Core::{HashAlgorithmNames, HashAlgorithmProvider},
        CryptographicBuffer,
    },
    Storage::Streams::DataReader,
    Web::Http::{
        Filters::{HttpBaseProtocolFilter, HttpCacheReadBehavior, HttpCacheWriteBehavior},
        HttpClient, HttpCompletionOption,
    },
};

/// `progress` gets the number of bytes so far. More than `limit` bytes is an error.
pub fn get(url: &str, limit: u64, mut progress: impl FnMut(u64)) -> Result<Vec<u8>> {
    let read = || -> windows::core::Result<_> {
        let filter = HttpBaseProtocolFilter::new()?;
        filter.SetAllowUI(false)?;
        let cache = filter.CacheControl()?;
        cache.SetReadBehavior(HttpCacheReadBehavior::NoCache)?;
        cache.SetWriteBehavior(HttpCacheWriteBehavior::NoCache)?;
        let client = HttpClient::Create(&filter)?;
        let agent = client.DefaultRequestHeaders()?.UserAgent()?;
        agent.TryParseAdd(&"Gromko".into())?;
        client
            .GetWithOptionAsync(
                &Uri::CreateUri(&url.into())?,
                HttpCompletionOption::ResponseHeadersRead,
            )?
            .join()
    };
    let response = read().context(tr!("no connection"))?;
    if !response.IsSuccessStatusCode()? {
        bail!(tr!(
            "the server returned error {}",
            response.StatusCode()?.0
        ));
    }
    let stream = response.Content()?.ReadAsInputStreamAsync()?.join()?;
    let reader = DataReader::CreateDataReader(&stream)?;
    let mut bytes = vec![];
    loop {
        let count = reader
            .LoadAsync(1 << 18)?
            .join()
            .context(tr!("the connection was lost"))?;
        if count == 0 {
            return Ok(bytes);
        }
        let start = bytes.len();
        bytes.resize(start + count as usize, 0);
        reader.ReadBytes(&mut bytes[start..])?;
        ensure!(
            bytes.len() as u64 <= limit,
            tr!("the file is larger than expected")
        );
        progress(bytes.len() as u64);
    }
}

pub fn sha256(bytes: &[u8]) -> Result<String> {
    let provider = HashAlgorithmProvider::OpenAlgorithm(&HashAlgorithmNames::Sha256()?)?;
    let hash = provider.HashData(&CryptographicBuffer::CreateFromByteArray(bytes)?)?;
    Ok(CryptographicBuffer::EncodeToHexString(&hash)?.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn hash_is_sha256() {
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(super::sha256(b"abc").unwrap(), expected);
    }
}
