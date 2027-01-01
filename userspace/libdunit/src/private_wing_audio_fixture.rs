//! Exact opt-in private one-Web PCM startup contract. Not a general service
//! registry, launch request or network/device authority. The trusted owner
//! reserves one existing typed pair; only its two actual children get peers.
pub const CATALOG: &str = "/system/boot-services/native-wing-audio.conf";
pub const SERVICE: &str = "/system/libexec/wing-native-pcm-service";
pub const ARG: &str = "--dunit-private-wing-audio";
pub const AUDIO_FD: u32 = 23;

// One exact declarative opt-in, not caller-selected paths or privileges.
pub fn exact_catalog(bytes: &[u8]) -> bool {
    bytes == b"format=1\nservice=\"/system/libexec/wing-native-pcm-service\"\n"
}

#[cfg(test)]
mod tests {
    #[test]
    fn exact_opt_in_only() {
        use super::*;
        let exact = b"format=1\nservice=\"/system/libexec/wing-native-pcm-service\"\n";
        assert!(exact_catalog(exact));
        assert!(!exact_catalog(b""));
        assert!(!exact_catalog(b"format=2\nservice=\"/system/libexec/wing-native-pcm-service\"\n"));
        assert!(!exact_catalog(b"format=1\nservice=\"/app/pcm_service_candidate\"\n"));
        assert!(!exact_catalog(b"format=1\nservice=\"/system/libexec/wing-native-pcm-service\"\nnetwork=true\n"));
    }
}
