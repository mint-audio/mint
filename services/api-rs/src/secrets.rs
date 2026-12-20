//! Secrets as they are kept in the database: AES-256-GCM with the server's ENCRYPTION_KEY, as `iv.tag.ciphertext`.
use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use rand::RngCore;

pub(super) fn encryption_key() -> Result<[u8; 32], ()> {
    let encoded = std::env::var("ENCRYPTION_KEY").map_err(|_| ())?;
    let decoded = STANDARD.decode(encoded).map_err(|_| ())?;
    decoded.try_into().map_err(|_| ())
}

pub(super) fn encrypt_secret(key: &[u8; 32], secret: &str) -> Result<String, ()> {
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| ())?;
    let mut nonce = [0; 12];
    rand::rngs::OsRng.fill_bytes(&mut nonce);
    let encrypted = cipher
        .encrypt(Nonce::from_slice(&nonce), secret.as_bytes())
        .map_err(|_| ())?;
    let split = encrypted.len().checked_sub(16).ok_or(())?;
    let (ciphertext, tag) = encrypted.split_at(split);
    Ok(format!(
        "{}.{}.{}",
        URL_SAFE_NO_PAD.encode(nonce),
        URL_SAFE_NO_PAD.encode(tag),
        URL_SAFE_NO_PAD.encode(ciphertext)
    ))
}

pub(super) fn decrypt_secret(key: &[u8; 32], payload: &str) -> Result<String, ()> {
    let mut parts = payload.split('.');
    let (Some(nonce), Some(tag), Some(ciphertext), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(());
    };
    let nonce = URL_SAFE_NO_PAD.decode(nonce).map_err(|_| ())?;
    let tag = URL_SAFE_NO_PAD.decode(tag).map_err(|_| ())?;
    let ciphertext = URL_SAFE_NO_PAD.decode(ciphertext).map_err(|_| ())?;
    if nonce.len() != 12 || tag.len() != 16 {
        return Err(());
    }
    let mut authenticated_ciphertext = ciphertext;
    authenticated_ciphertext.extend_from_slice(&tag);
    let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| ())?;
    let plaintext = cipher
        .decrypt(Nonce::from_slice(&nonce), authenticated_ciphertext.as_ref())
        .map_err(|_| ())?;
    String::from_utf8(plaintext).map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NODE_KEY: &str = "QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkI=";
    const NODE_CIPHERTEXT: &str = "AAECAwQFBgcICQoL.rnVrBLzCKk19EFNUGnZ2fw.cbviqZxfl2jvYzA-t680Vh_zoQ7F";

    #[test]
    fn it_opens_what_older_servers_sealed_and_what_it_seals_itself() {
        let key: [u8; 32] = STANDARD.decode(NODE_KEY).unwrap().try_into().unwrap();
        assert_eq!(decrypt_secret(&key, NODE_CIPHERTEXT).unwrap(), "test-secret-from-node");
        let payload = encrypt_secret(&key, "another-test-secret").unwrap();
        assert_eq!(payload.matches('.').count(), 2);
        assert_eq!(decrypt_secret(&key, &payload).unwrap(), "another-test-secret");
        assert!(decrypt_secret(&[1; 32], &payload).is_err());
    }
}
