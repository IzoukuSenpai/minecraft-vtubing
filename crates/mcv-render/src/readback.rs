//! Lecture GPU -> CPU de la texture de sortie par un anneau de trois tampons.
//!
//! La copie est encodee sur une image, le tampon est mappe de facon asynchrone
//! et l'image est livree au `poll` suivant : jamais d'attente du GPU, aucune
//! allocation par image (les tampons et le tampon de lignes serrees sont crees
//! une fois par taille).
//!
//! Developped by AzurHOSTS.com and powered by AzurWare.fr.

use std::sync::mpsc::{self, Receiver, Sender};

/// Nombre de tampons de lecture.
pub const RING_LEN: usize = 3;

/// Octets par pixel de la texture lue (RGBA 8 bits).
const BYTES_PER_PIXEL: u32 = 4;

/// Octets par ligne d'une copie texture -> tampon : `width * 4` arrondi au
/// multiple superieur de `wgpu::COPY_BYTES_PER_ROW_ALIGNMENT`. Sature au lieu de
/// deborder pour une largeur absurde.
pub fn padded_bytes_per_row(width: u32) -> u32 {
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    width
        .saturating_mul(BYTES_PER_PIXEL)
        .div_ceil(align)
        .saturating_mul(align)
}

/// Etat d'un tampon de l'anneau.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    Free,
    /// Reserve par `acquire` ou en cours de lecture apres `take_oldest_ready`.
    Busy,
    /// Copie soumise, mappage en attente.
    InFlight(u64),
    /// Mappe : l'image peut etre lue.
    Ready(u64),
}

/// Machine a etats pure (testable sans GPU) : chaque tampon est libre, occupe,
/// en vol ou pret. Une transition invalide (indice hors bornes, mauvais etat)
/// est ignoree.
#[derive(Debug)]
pub struct ReadbackRing {
    slots: [Slot; RING_LEN],
    dropped: u64,
}

impl Default for ReadbackRing {
    fn default() -> Self {
        Self::new()
    }
}

impl ReadbackRing {
    pub fn new() -> Self {
        ReadbackRing {
            slots: [Slot::Free; RING_LEN],
            dropped: 0,
        }
    }

    /// Reserve un tampon libre pour une copie. `None` : aucun tampon libre,
    /// l'image est abandonnee (et comptee).
    pub fn acquire(&mut self) -> Option<usize> {
        match self.slots.iter().position(|s| *s == Slot::Free) {
            Some(index) => {
                self.slots[index] = Slot::Busy;
                Some(index)
            }
            None => {
                self.dropped = self.dropped.saturating_add(1);
                None
            }
        }
    }

    /// La copie de l'image `frame` vers le tampon reserve `slot` est soumise.
    pub fn mark_submitted(&mut self, slot: usize, frame: u64) {
        if let Some(state @ Slot::Busy) = self.slots.get_mut(slot) {
            *state = Slot::InFlight(frame);
        }
    }

    /// Le mappage du tampon `slot` a abouti : son image est prete.
    pub fn mark_mapped(&mut self, slot: usize) {
        if let Some(state) = self.slots.get_mut(slot) {
            if let Slot::InFlight(frame) = *state {
                *state = Slot::Ready(frame);
            }
        }
    }

    /// Retire l'image prete la plus ancienne : `(tampon, image)`. Le tampon
    /// reste occupe jusqu'a `release`.
    pub fn take_oldest_ready(&mut self) -> Option<(usize, u64)> {
        let (index, frame) = self
            .slots
            .iter()
            .enumerate()
            .filter_map(|(index, state)| match state {
                Slot::Ready(frame) => Some((index, *frame)),
                _ => None,
            })
            .min_by_key(|(_, frame)| *frame)?;
        self.slots[index] = Slot::Busy;
        Some((index, frame))
    }

    /// Rend le tampon disponible, quel que soit son etat.
    pub fn release(&mut self, slot: usize) {
        if let Some(state) = self.slots.get_mut(slot) {
            *state = Slot::Free;
        }
    }

    /// Abandonne l'image du tampon `slot` (copie ou mappage en echec) : elle est
    /// comptee et le tampon redevient libre.
    pub fn abandon(&mut self, slot: usize) {
        if let Some(state) = self.slots.get_mut(slot) {
            if *state != Slot::Free {
                self.dropped = self.dropped.saturating_add(1);
                *state = Slot::Free;
            }
        }
    }

    /// Nombre d'images soumises ou pretes, pas encore livrees.
    pub fn pending(&self) -> usize {
        self.slots
            .iter()
            .filter(|s| matches!(s, Slot::InFlight(_) | Slot::Ready(_)))
            .count()
    }

    /// Nombre d'images abandonnees depuis la creation.
    pub fn dropped_frames(&self) -> u64 {
        self.dropped
    }
}

/// Reponse d'un mappage : jeton de la soumission, tampon, succes.
type MapReply = (u64, usize, bool);

/// Rappel de `Readback::poll` : octets RGBA (lignes serrees), largeur, hauteur,
/// numero de l'image.
pub type FrameCallback<'a> = dyn FnMut(&[u8], u32, u32, u64) + 'a;

/// Anneau de tampons `MAP_READ | COPY_DST` et sa machine a etats.
pub struct Readback {
    width: u32,
    height: u32,
    padded: u32,
    buffers: [wgpu::Buffer; RING_LEN],
    /// Jeton de la soumission en cours de chaque tampon (0 : aucune). Une
    /// reponse dont le jeton ne correspond plus (tampons recrees) est ignoree.
    tokens: [u64; RING_LEN],
    next_token: u64,
    ring: ReadbackRing,
    /// Images abandonnees par les redimensionnements (l'anneau est recree).
    dropped_before: u64,
    /// Lignes sans bourrage, quand `padded != width * 4`.
    tight: Vec<u8>,
    replies_tx: Sender<MapReply>,
    replies_rx: Receiver<MapReply>,
}

impl Readback {
    /// Cree les tampons pour une texture `width` x `height` (dimensions bornees
    /// a 1 ..= limite de texture du device).
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let (width, height) = clamp_size(device, width, height);
        let (replies_tx, replies_rx) = mpsc::channel();
        Readback {
            width,
            height,
            padded: padded_bytes_per_row(width),
            buffers: create_buffers(device, width, height),
            tokens: [0; RING_LEN],
            next_token: 1,
            ring: ReadbackRing::new(),
            dropped_before: 0,
            tight: tight_scratch(width, height),
            replies_tx,
            replies_rx,
        }
    }

    /// Taille de texture attendue par `submit`.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Change de taille : les images en vol sont abandonnees (et comptees),
    /// leurs reponses de mappage tardives sont ignorees.
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let (width, height) = clamp_size(device, width, height);
        if (width, height) == (self.width, self.height) {
            return;
        }
        let lost = u64::try_from(self.ring.pending()).unwrap_or(u64::MAX);
        self.dropped_before = self
            .dropped_before
            .saturating_add(self.ring.dropped_frames())
            .saturating_add(lost);
        for buffer in &self.buffers {
            buffer.destroy();
        }
        self.buffers = create_buffers(device, width, height);
        self.tokens = [0; RING_LEN];
        self.ring = ReadbackRing::new();
        self.width = width;
        self.height = height;
        self.padded = padded_bytes_per_row(width);
        self.tight = tight_scratch(width, height);
    }

    /// Encode la copie de `texture` vers un tampon libre et demande son mappage.
    /// `false` si l'image est abandonnee (comptee) : aucun tampon libre, ou
    /// texture qui n'est pas RGBA 8 bits a la taille attendue.
    pub fn submit(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
        frame: u64,
    ) -> bool {
        let compatible = texture.width() == self.width
            && texture.height() == self.height
            && texture.format().block_copy_size(None) == Some(BYTES_PER_PIXEL);
        if !compatible {
            self.dropped_before = self.dropped_before.saturating_add(1);
            return false;
        }
        let Some(slot) = self.ring.acquire() else {
            return false;
        };
        let Some(buffer) = self.buffers.get(slot) else {
            self.ring.abandon(slot);
            return false;
        };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("mcv-render readback"),
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.padded),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));

        let token = self.next_token;
        self.next_token = self.next_token.wrapping_add(1).max(1);
        self.tokens[slot] = token;
        self.ring.mark_submitted(slot, frame);
        // Le rappel peut s'executer sur n'importe quel thread qui interroge le
        // device : il ne fait que poster la reponse.
        let replies = self.replies_tx.clone();
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = replies.send((token, slot, result.is_ok()));
            });
        true
    }

    /// Non bloquant : interroge le device, puis appelle
    /// `on_frame(rgba, width, height, frame)` pour chaque image prete, de la plus
    /// ancienne a la plus recente (lignes serrees, sans bourrage), et libere son
    /// tampon. Latence : une image.
    pub fn poll(&mut self, device: &wgpu::Device, on_frame: &mut FrameCallback<'_>) {
        if self.ring.pending() == 0 {
            return;
        }
        // Une erreur du device se traduit par des mappages en echec, traites plus bas.
        let _ = device.poll(wgpu::PollType::Poll);
        while let Ok((token, slot, ok)) = self.replies_rx.try_recv() {
            if self.tokens.get(slot) != Some(&token) {
                continue;
            }
            if ok {
                self.ring.mark_mapped(slot);
            } else {
                self.tokens[slot] = 0;
                self.ring.abandon(slot);
            }
        }
        while let Some((slot, frame)) = self.ring.take_oldest_ready() {
            if self.deliver(slot, frame, on_frame) {
                self.ring.release(slot);
            } else {
                self.ring.abandon(slot);
            }
            if let Some(token) = self.tokens.get_mut(slot) {
                *token = 0;
            }
        }
    }

    /// Lit le tampon mappe `slot`, le livre, puis le demappe. `false` si la
    /// plage mappee est indisponible ou trop courte.
    fn deliver(&mut self, slot: usize, frame: u64, on_frame: &mut FrameCallback<'_>) -> bool {
        let Some(buffer) = self.buffers.get(slot) else {
            return false;
        };
        let row = self.width as usize * BYTES_PER_PIXEL as usize;
        let padded = self.padded as usize;
        let delivered = match buffer.slice(..).get_mapped_range() {
            Ok(view) => {
                let data: &[u8] = &view;
                if padded == row {
                    match data.get(..self.tight_len()) {
                        Some(rgba) => {
                            on_frame(rgba, self.width, self.height, frame);
                            true
                        }
                        None => false,
                    }
                } else if data.len() >= padded.saturating_mul(self.height as usize) {
                    for (dst, src) in self.tight.chunks_exact_mut(row).zip(data.chunks(padded)) {
                        if let Some(src) = src.get(..row) {
                            dst.copy_from_slice(src);
                        }
                    }
                    on_frame(&self.tight, self.width, self.height, frame);
                    true
                } else {
                    false
                }
            }
            Err(_) => false,
        };
        buffer.unmap();
        delivered
    }

    fn tight_len(&self) -> usize {
        self.width as usize * self.height as usize * BYTES_PER_PIXEL as usize
    }

    /// Nombre d'images soumises pas encore livrees.
    pub fn pending(&self) -> usize {
        self.ring.pending()
    }

    /// Nombre d'images abandonnees depuis la creation (anneau plein, taille
    /// changee, mappage en echec).
    pub fn dropped_frames(&self) -> u64 {
        self.dropped_before
            .saturating_add(self.ring.dropped_frames())
    }
}

fn clamp_size(device: &wgpu::Device, width: u32, height: u32) -> (u32, u32) {
    let max = device.limits().max_texture_dimension_2d.max(1);
    (width.clamp(1, max), height.clamp(1, max))
}

fn create_buffers(device: &wgpu::Device, width: u32, height: u32) -> [wgpu::Buffer; RING_LEN] {
    let size = u64::from(padded_bytes_per_row(width)) * u64::from(height);
    std::array::from_fn(|_| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mcv-render readback"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    })
}

/// Tampon des lignes serrees ; vide quand les lignes du GPU n'ont pas de bourrage.
fn tight_scratch(width: u32, height: u32) -> Vec<u8> {
    if padded_bytes_per_row(width) == width.saturating_mul(BYTES_PER_PIXEL) {
        Vec::new()
    } else {
        vec![0; width as usize * height as usize * BYTES_PER_PIXEL as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padded_bytes_per_row_is_aligned_and_minimal() {
        assert_eq!(padded_bytes_per_row(640), 2560);
        assert_eq!(padded_bytes_per_row(641), 2816);
        assert_eq!(padded_bytes_per_row(1280), 5120);
        assert_eq!(padded_bytes_per_row(1920), 7680);
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        for width in 1..=2048u32 {
            let padded = padded_bytes_per_row(width);
            assert_eq!(padded % align, 0, "{width}");
            assert!(padded >= width * 4, "{width}");
            assert!(padded - width * 4 < align, "{width}");
        }
        // Largeur absurde : pas de debordement.
        assert!(padded_bytes_per_row(u32::MAX) >= u32::MAX - align);
    }

    #[test]
    fn ring_acquire_until_exhausted_then_none() {
        let mut ring = ReadbackRing::new();
        for _ in 0..RING_LEN {
            assert!(ring.acquire().is_some());
        }
        assert_eq!(ring.acquire(), None);
        assert_eq!(ring.acquire(), None);
    }

    #[test]
    fn ring_never_hands_out_a_busy_slot() {
        let mut ring = ReadbackRing::new();
        let a = ring.acquire().unwrap();
        let b = ring.acquire().unwrap();
        assert_ne!(a, b);
        ring.mark_submitted(a, 1);
        ring.mark_submitted(b, 2);
        let c = ring.acquire().unwrap();
        assert!(c != a && c != b);
        ring.mark_submitted(c, 3);
        // En vol, pret ou en cours de lecture : jamais redonne.
        ring.mark_mapped(a);
        assert_eq!(ring.acquire(), None);
        assert_eq!(ring.take_oldest_ready(), Some((a, 1)));
        assert_eq!(ring.acquire(), None);
        ring.release(a);
        assert_eq!(ring.acquire(), Some(a));
    }

    #[test]
    fn ring_delivers_oldest_ready_first() {
        let mut ring = ReadbackRing::new();
        let slots: Vec<usize> = (0..RING_LEN).map(|_| ring.acquire().unwrap()).collect();
        // Images soumises dans le desordre des tampons.
        ring.mark_submitted(slots[0], 12);
        ring.mark_submitted(slots[1], 10);
        ring.mark_submitted(slots[2], 11);
        // Rien n'est pret tant que le mappage n'a pas repondu.
        assert_eq!(ring.take_oldest_ready(), None);
        for slot in &slots {
            ring.mark_mapped(*slot);
        }
        assert_eq!(ring.take_oldest_ready(), Some((slots[1], 10)));
        assert_eq!(ring.take_oldest_ready(), Some((slots[2], 11)));
        assert_eq!(ring.take_oldest_ready(), Some((slots[0], 12)));
        assert_eq!(ring.take_oldest_ready(), None);
    }

    #[test]
    fn ring_counts_dropped_frames() {
        let mut ring = ReadbackRing::new();
        assert_eq!(ring.dropped_frames(), 0);
        for _ in 0..RING_LEN {
            ring.acquire().unwrap();
        }
        assert_eq!(ring.dropped_frames(), 0);
        assert_eq!(ring.acquire(), None);
        assert_eq!(ring.acquire(), None);
        assert_eq!(ring.dropped_frames(), 2);
        // Un mappage en echec compte aussi, une seule fois.
        ring.mark_submitted(0, 1);
        ring.abandon(0);
        ring.abandon(0);
        assert_eq!(ring.dropped_frames(), 3);
    }

    #[test]
    fn ring_release_makes_slot_available_again() {
        let mut ring = ReadbackRing::new();
        let slots: Vec<usize> = (0..RING_LEN).map(|_| ring.acquire().unwrap()).collect();
        assert_eq!(ring.acquire(), None);
        ring.release(slots[1]);
        assert_eq!(ring.acquire(), Some(slots[1]));
        assert_eq!(ring.pending(), 0);
    }

    #[test]
    fn ring_ignores_invalid_transitions() {
        let mut ring = ReadbackRing::new();
        ring.mark_submitted(RING_LEN, 1);
        ring.mark_mapped(RING_LEN + 7);
        ring.release(usize::MAX);
        ring.abandon(usize::MAX);
        // Tampon libre : ni soumission ni mappage possibles.
        ring.mark_submitted(0, 1);
        ring.mark_mapped(0);
        assert_eq!(ring.take_oldest_ready(), None);
        assert_eq!(ring.pending(), 0);
        assert_eq!(ring.dropped_frames(), 0);
    }
}
