use super::*;

const NODE_KEY: &str = "QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkI=";
const NODE_CIPHERTEXT: &str =
    "AAECAwQFBgcICQoL.rnVrBLzCKk19EFNUGnZ2fw.cbviqZxfl2jvYzA-t680Vh_zoQ7F";

fn test_key() -> [u8; 32] {
    STANDARD.decode(NODE_KEY).unwrap().try_into().unwrap()
}

#[test]
fn decrypts_node_aes_gcm_payload() {
    assert_eq!(
        decrypt_secret(&test_key(), NODE_CIPHERTEXT).unwrap(),
        "test-secret-from-node"
    );
}

#[test]
fn encrypted_secret_uses_the_shared_wire_format() {
    let payload = encrypt_secret(&test_key(), "another-test-secret").unwrap();
    assert_eq!(payload.matches('.').count(), 2);
    assert_eq!(
        decrypt_secret(&test_key(), &payload).unwrap(),
        "another-test-secret"
    );
}

#[test]
fn spotify_credentials_are_trimmed_and_strictly_validated() {
    let valid = json!({
        "clientId": "  SpotifyClientId123  ",
        "clientSecret": "  SpotifyClientSecret123  "
    });
    let parsed = parse_change(&valid).unwrap();
    assert_eq!(parsed.client_id, "SpotifyClientId123");
    assert_eq!(
        parsed.client_secret.as_deref(),
        Some("SpotifyClientSecret123")
    );
    assert!(
        parse_change(&json!({"clientId":"short","clientSecret":"long-enough-secret"})).is_none()
    );
    assert!(parse_change(&json!({
        "clientId":"SpotifyClientId123",
        "clientSecret":null
    }))
    .is_none());
    assert!(parse_change(&json!({
        "clientId":"SpotifyClientId123",
        "clientSecret":"SpotifyClientSecret123",
        "unexpected":true
    }))
    .is_none());
}

#[test]
fn credentials_with_punctuation_are_refused() {
    let google = json!({
        "clientId": "123456789-abc_def.apps.googleusercontent.com",
        "clientSecret": "GOCSPX-abc_DEF-123456789012345"
    });
    assert!(parse_change(&google).is_none());
}
