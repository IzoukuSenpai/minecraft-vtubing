//! Petites enveloppes sures autour des appels Media Foundation : un appel
//! `unsafe` par fonction, toutes les tailles bornees avant usage.

use std::time::Instant;

use mcv_ipc::layout::Dims;
use windows::core::{IUnknown, Interface, Result, GUID};
use windows::Win32::Foundation::{E_UNEXPECTED, S_OK};
use windows::Win32::Media::KernelStreaming::PINNAME_VIDEO_CAPTURE;
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFMediaBuffer, IMFMediaEventQueue, IMFMediaType, IMFPresentationDescriptor,
    IMFSample, IMFStreamDescriptor, MFCreate2DMediaBuffer, MFCreateAttributes, MFCreateEventQueue,
    MFCreateMediaType, MFCreatePresentationDescriptor, MFCreateSample, MFCreateStreamDescriptor,
    MFFrameSourceTypes_Color, MFGetSystemTime, MFMediaType_Video, MFNominalRange_16_235,
    MFSampleExtension_Token, MFVideoFormat_NV12, MFVideoInterlace_Progressive,
    MFVideoTransferMatrix_BT601, MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES,
    MF_DEVICESTREAM_FRAMESERVER_SHARED, MF_DEVICESTREAM_STREAM_CATEGORY, MF_DEVICESTREAM_STREAM_ID,
    MF_EVENT_TYPE, MF_MT_ALL_SAMPLES_INDEPENDENT, MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE,
    MF_MT_FIXED_SIZE_SAMPLES, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
    MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SAMPLE_SIZE, MF_MT_SUBTYPE,
    MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_YUV_MATRIX,
};

use crate::frames::FrameProvider;
use crate::types::{
    advertised_dims, advertised_types, default_dims, MediaTypeSpec, Subtype, FOURCC_NV12,
    FRAME_DURATION_100NS,
};

fn pack(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

pub(super) fn new_attributes() -> Result<IMFAttributes> {
    let mut out: Option<IMFAttributes> = None;
    // SAFETY: `out` est un pointeur de sortie valide ; MF y place un objet
    // deja reference, repris par `Option<IMFAttributes>`.
    unsafe { MFCreateAttributes(&mut out, 8) }?;
    out.ok_or_else(|| E_UNEXPECTED.into())
}

pub(super) fn new_event_queue() -> Result<IMFMediaEventQueue> {
    // SAFETY: creation sans argument ; l'objet rendu est possede par l'appelant.
    unsafe { MFCreateEventQueue() }
}

fn set_u32(attrs: &IMFAttributes, key: &GUID, value: u32) -> Result<()> {
    // SAFETY: `key` est une reference valide pendant l'appel ; objet vivant.
    unsafe { attrs.SetUINT32(key, value) }
}

fn set_u64(attrs: &IMFAttributes, key: &GUID, value: u64) -> Result<()> {
    // SAFETY: `key` est une reference valide pendant l'appel ; objet vivant.
    unsafe { attrs.SetUINT64(key, value) }
}

fn set_guid(attrs: &IMFAttributes, key: &GUID, value: &GUID) -> Result<()> {
    // SAFETY: `key` et `value` sont des references valides pendant l'appel.
    unsafe { attrs.SetGUID(key, value) }
}

/// Evenement sans valeur (`MESourceStarted`, `MEStreamStopped`...).
pub(super) fn queue_event(queue: &IMFMediaEventQueue, kind: MF_EVENT_TYPE) -> Result<()> {
    // SAFETY: file vivante ; GUID nul valide pendant l'appel ; valeur nulle
    // autorisee (evenement sans donnee).
    unsafe { queue.QueueEventParamVar(kind.0 as u32, &GUID::zeroed(), S_OK, core::ptr::null()) }
}

/// Evenement portant un objet (`MENewStream`, `MEMediaSample`...).
pub(super) fn queue_event_object(
    queue: &IMFMediaEventQueue,
    kind: MF_EVENT_TYPE,
    object: &IUnknown,
) -> Result<()> {
    // SAFETY: file vivante ; `object` vit pendant l'appel, la file prend sa
    // propre reference.
    unsafe { queue.QueueEventParamUnk(kind.0 as u32, &GUID::zeroed(), S_OK, object) }
}

pub(super) fn shutdown_queue(queue: &IMFMediaEventQueue) -> Result<()> {
    // SAFETY: appel sans argument sur notre propre file.
    unsafe { queue.Shutdown() }
}

/// Attributs exiges par le Frame Server sur un flux de camera.
pub(super) fn set_stream_attributes(attrs: &IMFAttributes) -> Result<()> {
    set_guid(
        attrs,
        &MF_DEVICESTREAM_STREAM_CATEGORY,
        &PINNAME_VIDEO_CAPTURE,
    )?;
    set_u32(attrs, &MF_DEVICESTREAM_STREAM_ID, 0)?;
    set_u32(
        attrs,
        &MF_DEVICESTREAM_ATTRIBUTE_FRAMESOURCE_TYPES,
        MFFrameSourceTypes_Color.0 as u32,
    )?;
    set_u32(attrs, &MF_DEVICESTREAM_FRAMESERVER_SHARED, 1)
}

fn media_type(spec: MediaTypeSpec) -> Result<IMFMediaType> {
    let Dims { width, height } = spec.dims;
    let subtype = match spec.subtype {
        Subtype::Nv12 => &MFVideoFormat_NV12,
    };
    let sample_size = u32::try_from(spec.dims.nv12_len()).map_err(|_| E_UNEXPECTED)?;
    // SAFETY: creation sans argument ; l'objet rendu est possede ici.
    let t = unsafe { MFCreateMediaType() }?;
    set_guid(&t, &MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    set_guid(&t, &MF_MT_SUBTYPE, subtype)?;
    set_u64(&t, &MF_MT_FRAME_SIZE, pack(width, height))?;
    set_u64(&t, &MF_MT_FRAME_RATE, pack(spec.fps, 1))?;
    set_u64(&t, &MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
    set_u32(
        &t,
        &MF_MT_INTERLACE_MODE,
        MFVideoInterlace_Progressive.0 as u32,
    )?;
    // Pas positif : image a l'endroit (premiere ligne en haut).
    set_u32(&t, &MF_MT_DEFAULT_STRIDE, width)?;
    set_u32(&t, &MF_MT_SAMPLE_SIZE, sample_size)?;
    set_u32(&t, &MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
    set_u32(&t, &MF_MT_FIXED_SIZE_SAMPLES, 1)?;
    set_u32(
        &t,
        &MF_MT_AVG_BITRATE,
        sample_size.saturating_mul(8).saturating_mul(spec.fps),
    )?;
    set_u32(&t, &MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT601.0 as u32)?;
    set_u32(
        &t,
        &MF_MT_VIDEO_NOMINAL_RANGE,
        MFNominalRange_16_235.0 as u32,
    )?;
    Ok(t)
}

/// Descripteur du flux unique : tous les types annonces, le premier courant.
pub(super) fn stream_descriptor() -> Result<IMFStreamDescriptor> {
    let mut types: Vec<Option<IMFMediaType>> = Vec::new();
    for spec in advertised_types() {
        types.push(Some(media_type(spec)?));
    }
    // SAFETY: `types` est une tranche d'interfaces vivantes pendant l'appel ;
    // le descripteur prend ses propres references.
    let sd = unsafe { MFCreateStreamDescriptor(0, &types) }?;
    let attrs: IMFAttributes = sd.cast()?;
    set_stream_attributes(&attrs)?;
    // SAFETY: appel sans argument sur un objet vivant.
    let handler = unsafe { sd.GetMediaTypeHandler() }?;
    if let Some(Some(first)) = types.first() {
        // SAFETY: `first` est un type media vivant pendant l'appel.
        unsafe { handler.SetCurrentMediaType(first) }?;
    }
    Ok(sd)
}

/// Taille du type courant du descripteur. Toute valeur qui n'est pas
/// exactement un type annonce (ou toute erreur) donne la taille par defaut :
/// le consommateur ne peut pas imposer une taille arbitraire.
pub(super) fn selected_dims(sd: &IMFStreamDescriptor) -> Dims {
    current_frame_size(sd)
        .and_then(|packed| advertised_dims((packed >> 32) as u32, packed as u32))
        .unwrap_or(default_dims())
}

fn current_frame_size(sd: &IMFStreamDescriptor) -> Option<u64> {
    // SAFETY: appel sans argument sur un objet vivant.
    let handler = unsafe { sd.GetMediaTypeHandler() }.ok()?;
    // SAFETY: appel sans argument sur un objet vivant.
    let current = unsafe { handler.GetCurrentMediaType() }.ok()?;
    // SAFETY: cle valide pendant l'appel ; objet vivant.
    unsafe { current.GetUINT64(&MF_MT_FRAME_SIZE) }.ok()
}

pub(super) fn presentation_descriptor(
    sd: &IMFStreamDescriptor,
) -> Result<IMFPresentationDescriptor> {
    let streams = [Some(sd.clone())];
    // SAFETY: tranche d'un descripteur vivant pendant l'appel.
    let pd = unsafe { MFCreatePresentationDescriptor(Some(&streams)) }?;
    // SAFETY: l'index 0 existe (un flux).
    unsafe { pd.SelectStream(0) }?;
    Ok(pd)
}

/// Fabrique un echantillon NV12 de `dims` rempli par `provider`.
///
/// Le tampon est verrouille en mode contigu (`IMFMediaBuffer::Lock`) : Media
/// Foundation garantit alors une image serree de `nv12_len` octets et rend la
/// taille reellement inscriptible, verifiee avant toute ecriture. Une seule
/// copie : de la section (ou de l'image de remplacement) vers ce tampon.
pub(super) fn make_sample(
    dims: Dims,
    provider: &mut dyn FrameProvider,
    now: Instant,
    token: Option<&IUnknown>,
) -> Result<IMFSample> {
    let len = dims.nv12_len();
    let len32 = u32::try_from(len).map_err(|_| E_UNEXPECTED)?;
    // SAFETY: dimensions bornees (types annonces seulement) ; l'objet rendu est
    // possede ici.
    let buffer = unsafe { MFCreate2DMediaBuffer(dims.width, dims.height, FOURCC_NV12, false) }?;
    fill_buffer(&buffer, len, provider, now)?;
    // SAFETY: `len32` <= taille maximale du tampon (verifie par `fill_buffer`).
    unsafe { buffer.SetCurrentLength(len32) }?;
    // SAFETY: creation sans argument ; l'objet rendu est possede ici.
    let sample = unsafe { MFCreateSample() }?;
    // SAFETY: `buffer` vit pendant l'appel ; l'echantillon prend sa reference.
    unsafe { sample.AddBuffer(&buffer) }?;
    // SAFETY: lecture de l'horloge systeme MF, sans argument.
    let time = unsafe { MFGetSystemTime() };
    // SAFETY: appel sur un objet vivant, valeur simple.
    unsafe { sample.SetSampleTime(time) }?;
    // SAFETY: appel sur un objet vivant, valeur simple.
    unsafe { sample.SetSampleDuration(FRAME_DURATION_100NS) }?;
    if let Some(token) = token {
        // SAFETY: cle valide ; `token` vit pendant l'appel, l'echantillon
        // prend sa propre reference.
        unsafe { sample.SetUnknown(&MFSampleExtension_Token, token) }?;
    }
    Ok(sample)
}

fn fill_buffer(
    buffer: &IMFMediaBuffer,
    len: usize,
    provider: &mut dyn FrameProvider,
    now: Instant,
) -> Result<()> {
    let mut data: *mut u8 = core::ptr::null_mut();
    let mut max_len: u32 = 0;
    // SAFETY: pointeurs de sortie valides ; `Unlock` est appele ci-dessous sur
    // tous les chemins qui suivent un `Lock` reussi.
    unsafe { buffer.Lock(&mut data, Some(&mut max_len), None) }?;
    let fits = !data.is_null() && len > 0 && len <= max_len as usize;
    if fits {
        // SAFETY: `Lock` a reussi : `data` pointe sur `max_len` octets
        // inscriptibles jusqu'a `Unlock`, et `len <= max_len` vient d'etre
        // verifie. Personne d'autre n'accede au tampon (il n'est pas encore
        // attache a un echantillon).
        let dst = unsafe { core::slice::from_raw_parts_mut(data, len) };
        let _ = provider.next_frame(now, dst);
    }
    // SAFETY: appaire avec le `Lock` reussi ci-dessus ; `dst` n'est plus utilise.
    unsafe { buffer.Unlock() }?;
    if fits {
        Ok(())
    } else {
        Err(E_UNEXPECTED.into())
    }
}
