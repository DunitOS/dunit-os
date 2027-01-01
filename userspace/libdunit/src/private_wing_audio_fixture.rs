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

// Separate opt-in catalog and role, never recognized by the single-peer build.
#[cfg(feature="private-wing-scoped-pair-audio")]
pub const PAIR_ARG: &str = "--dunit-private-wing-audio-pair";
#[cfg(feature="private-wing-scoped-pair-audio")]
pub const PAIR_FD: u32 = 24;
#[cfg(feature="private-wing-scoped-pair-audio")]
pub fn exact_pair_catalog(bytes:&[u8])->bool{
    bytes==b"format=1\nservice=\"/system/libexec/wing-native-pcm-service\"\nprofile=scoped-pair\n"
}
#[cfg(feature="private-wing-scoped-pair-audio")]
pub fn valid_pair_source_fds(fds:&[u32])->bool{
    matches!(fds.len(),2|4) && fds.iter().enumerate().all(|(i,&fd)|
        (3..1024).contains(&fd) && !(20..=PAIR_FD).contains(&fd)
            && !fds[..i].contains(&fd))
}

#[cfg(all(test,feature="private-wing-scoped-pair-audio"))]
mod scoped_tests {
    use super::*;
    #[test]
    fn exclusive_catalogs() {
        let single=b"format=1\nservice=\"/system/libexec/wing-native-pcm-service\"\n";
        let pair=b"format=1\nservice=\"/system/libexec/wing-native-pcm-service\"\nprofile=scoped-pair\n";
        assert!(exact_catalog(single) && !exact_pair_catalog(single));
        assert!(exact_pair_catalog(pair) && !exact_catalog(pair));
        assert!(!exact_pair_catalog(&pair[..pair.len()-1]));
        let mut extra=pair.to_vec();extra.extend_from_slice(b"network=true\n");
        assert!(!exact_pair_catalog(&extra));
    }
    #[test]
    fn exact_private_source_slots() {
        assert!(valid_pair_source_fds(&[3,4,5,6]));
        assert!(valid_pair_source_fds(&[7,19]));
        for bad in [0,1,2,20,21,22,AUDIO_FD,PAIR_FD,1024,u32::MAX] {
            assert!(!valid_pair_source_fds(&[7,bad]));
            assert!(!valid_pair_source_fds(&[4,5,6,bad]));
        }
        for bad in [&[][..],&[3][..],&[4,5,6][..],&[4,5,6,7,8][..],&[6,6][..],&[7,8,7,9][..]] {
            assert!(!valid_pair_source_fds(bad));
        }
    }
}
