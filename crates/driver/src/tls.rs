pub fn install_tls_crypto_provider() {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tls_client_config_builds_without_ambiguous_crypto_provider_panic() {
        install_tls_crypto_provider();
        let roots = rustls::RootCertStore::empty();
        let config = rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let installed = rustls::crypto::CryptoProvider::get_default().expect("provider installed");
        assert!(std::sync::Arc::ptr_eq(config.crypto_provider(), installed));
    }
}
