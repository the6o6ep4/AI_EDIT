//! Зберігання API-ключа: лише системне сховище секретів (Windows Credential Manager,
//! macOS Keychain, Linux Secret Service). У файли налаштувань ключ не пишеться ніколи.

const SERVICE: &str = "edit-room";
const ACCOUNT: &str = "anthropic-api-key";

pub fn load_key() -> Option<String> {
    if let Ok(k) = std::env::var("ANTHROPIC_API_KEY") {
        if !k.trim().is_empty() {
            return Some(k.trim().to_string());
        }
    }
    keyring::Entry::new(SERVICE, ACCOUNT).ok()?.get_password().ok().filter(|k| !k.is_empty())
}

/// Зберігає ключ. Повертає помилку, якщо системного сховища немає (тоді ключ живе лише до закриття програми).
pub fn save_key(key: &str) -> Result<(), String> {
    let e = keyring::Entry::new(SERVICE, ACCOUNT).map_err(|e| e.to_string())?;
    e.set_password(key.trim()).map_err(|e| e.to_string())
}

pub fn delete_key() {
    if let Ok(e) = keyring::Entry::new(SERVICE, ACCOUNT) {
        let _ = e.delete_credential();
    }
}

/// `sk-ant-…abcd` — для показу в UI.
pub fn mask(key: &str) -> String {
    let tail: String = key.chars().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
    format!("sk-ant-…{tail}")
}
