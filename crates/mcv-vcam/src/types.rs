//! Types media annonces par la camera (logique pure, sans COM).

use mcv_ipc::layout::Dims;

/// Cadence unique annoncee et servie.
pub(crate) const FPS: u32 = 30;
/// Duree d'une image en unites de 100 ns (1/30 s).
pub(crate) const FRAME_DURATION_100NS: i64 = 333_333;
/// FOURCC `NV12` (octets 'N' 'V' '1' '2', petit-boutiste).
pub(crate) const FOURCC_NV12: u32 = u32::from_le_bytes(*b"NV12");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Subtype {
    Nv12,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MediaTypeSpec {
    pub dims: Dims,
    pub fps: u32,
    pub subtype: Subtype,
}

const fn nv12(width: u32, height: u32) -> MediaTypeSpec {
    MediaTypeSpec {
        dims: Dims { width, height },
        fps: FPS,
        subtype: Subtype::Nv12,
    }
}

/// Types annonces, le premier est le type par defaut. NV12 seulement : le
/// repli RGB32 n'est ajoute que si une application l'exige (matrice de
/// livraison).
pub(crate) const fn advertised_types() -> [MediaTypeSpec; 3] {
    [nv12(1280, 720), nv12(640, 360), nv12(1920, 1080)]
}

/// Dimensions par defaut (premier type annonce).
pub(crate) const fn default_dims() -> Dims {
    advertised_types()[0].dims
}

/// `Some(dims)` seulement si (largeur, hauteur) est exactement un type annonce.
/// Toute autre valeur (y compris venant d'un consommateur) est refusee.
pub(crate) fn advertised_dims(width: u32, height: u32) -> Option<Dims> {
    advertised_types()
        .iter()
        .map(|spec| spec.dims)
        .find(|d| d.width == width && d.height == height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advertised_types_start_with_nv12_720p30() {
        let first = advertised_types()[0];
        assert_eq!(
            first,
            MediaTypeSpec {
                dims: Dims {
                    width: 1280,
                    height: 720
                },
                fps: 30,
                subtype: Subtype::Nv12
            }
        );
        assert_eq!(default_dims(), first.dims);
    }

    #[test]
    fn advertised_dims_are_within_ipc_bounds() {
        for spec in advertised_types() {
            assert_eq!(spec.dims.validate(), Ok(spec.dims));
            assert_eq!(spec.fps, FPS);
        }
    }

    #[test]
    fn only_advertised_dims_are_accepted() {
        assert!(advertised_dims(1280, 720).is_some());
        assert!(advertised_dims(640, 360).is_some());
        assert!(advertised_dims(1920, 1080).is_some());
        for (w, h) in [
            (0, 0),
            (1280, 721),
            (720, 1280),
            (u32::MAX, u32::MAX),
            (16, 16),
        ] {
            assert_eq!(advertised_dims(w, h), None, "{w}x{h}");
        }
    }

    #[test]
    fn fourcc_and_duration_are_consistent() {
        assert_eq!(FOURCC_NV12, 0x3231_564e);
        assert_eq!(FRAME_DURATION_100NS, 10_000_000 / i64::from(FPS));
    }
}
