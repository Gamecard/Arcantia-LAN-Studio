//! Personagem do jogador. **O servidor é a fonte de verdade**: o cliente nunca decide casa,
//! aparência ou posição. Ele só recebe esses dados e os aplica na engine.
//!
//! Ciclo de vida:
//! 1. cadastro + criação no launcher ([`crate::accounts::AccountAction::CreateCharacter`]):
//!    nome (= usuário), casa e tipo de corpo. O personagem nasce **sem visual** (`look = None`);
//! 2. primeira entrada no jogo: o mod abre o criador de personagem do próprio jogo; ao final,
//!    lê o visual escolhido e envia [`crate::ClientMessage::SubmitLook`]. O servidor valida e
//!    grava (uma única vez; depois disso o visual é imutável pelo cliente);
//! 3. entradas seguintes: o [`crate::Welcome`] traz o [`Character`] completo e o mod aplica
//!    visual e posição. Os outros jogadores recebem o mesmo visual em
//!    [`crate::PlayerInfo::look`] para desenhar o boneco remoto.
//!
//! O visual espelha o sistema do jogo (`Phoenix.AvatarPresetsManager`): um nome de preset
//! (`FName`) por slot de `Phoenix.EAvatarPresetType`.

use serde::{Deserialize, Serialize};

use crate::math::Vec3;
use crate::messages::Appearance;

/// Personagem como o servidor o guarda.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Character {
    /// Nome exibido (igual ao nome da conta).
    pub name: String,
    /// Casa e tipo de corpo escolhidos na criação.
    pub appearance: Appearance,
    /// Visual detalhado. `None` = ainda não passou pelo criador do jogo.
    pub look: Option<CharacterLook>,
    /// Última posição salva. `None` = nunca entrou no mundo.
    pub spawn: Option<SavedTransform>,
}

/// Posição persistida no banco.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SavedTransform {
    pub position: Vec3,
    /// Rotação horizontal (graus).
    pub yaw: f32,
}

/// Visual do personagem: um preset por slot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterLook {
    pub presets: Vec<AvatarPreset>,
}

impl CharacterLook {
    pub fn get(&self, slot: AvatarSlot) -> Option<&str> {
        self.presets
            .iter()
            .find(|p| p.slot == slot)
            .map(|p| p.name.as_str())
    }
}

/// Maximale Anzahl an synchronisierten Kleidungs-/Outfit-Slots pro Spieler.
pub const MAX_OUTFIT_SLOTS: usize = 24;
/// Maximale Länge eines Outfit-Slot-Namens (`FName` aus `GetAllOutfitItemTypes`).
pub const OUTFIT_SLOT_MAX: usize = 64;
/// Maximale Länge eines `CharacterPiece`-Namens (`FName` aus `GetAddOnMeshPieceName`).
pub const OUTFIT_PIECE_MAX: usize = 128;

/// Ein einzelnes sichtbares Kleidungs-/Transmog-Teil (`UCustomizableCharacterComponent`).
///
/// `piece == ""` bedeutet: Slot wurde ausgezogen oder per Transmog unsichtbar geschaltet.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct OutfitPiece {
    pub slot: String,
    pub piece: String,
}

/// Kompletter sichtbarer Kleidungs-/Transmog-Zustand eines Spielers (v8).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CharacterOutfit {
    pub pieces: Vec<OutfitPiece>,
}

/// Maximale Anzahl gespeicherter Zauber-Slots pro Charakter (4 Gruppen × 4 Slots + Reserve).
pub const MAX_SPELL_SLOTS: usize = 32;
/// Maximale Länge eines Zaubernamens im `QuickActionManager`.
pub const SPELL_SLOT_NAME_MAX: usize = 64;

/// Ein gespeicherter Zauber-Slot im Spiel (`QuickActionManager`, Gruppen 0..3, Slots 0..3) (v9).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SavedSpellSlot {
    pub group: u8,
    pub slot: u8,
    pub action: u8,
    pub spell: String,
}

/// Maximale Nutzdaten-Größe pro `GameStateChunk` (passt bequem in `MAX_FRAME_SIZE`).
pub const GAME_STATE_CHUNK_MAX: usize = 64 * 1024;
/// Maximale Gesamtgröße eines komprimierten In-Memory-Spielstand-Snapshots (4 MiB).
pub const GAME_STATE_MAX_BYTES: usize = 4 * 1024 * 1024;
/// Maximale Chunk-Anzahl pro Spielstand-Snapshot.
pub const GAME_STATE_MAX_CHUNKS: u16 = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvatarPreset {
    pub slot: AvatarSlot,
    /// Nome do preset no jogo (`FName` de um `UAvatarPresetDefinition`).
    pub name: String,
}

/// Slots de visual. **A ordem segue `Phoenix.EAvatarPresetType`** (valor numérico = índice):
/// não reordene (quebra o protocolo e a conversão no mod).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AvatarSlot {
    EyebrowColor,
    EyebrowShape,
    EyeColor,
    FaceMarking0,
    FaceMarking1,
    FaceMarking2,
    FaceMarking3,
    MakeupLip,
    MakeupEyeliner,
    MakeupEyeshadow,
    MakeupBlush,
    HairColor,
    HairStyle,
    HeadStyle,
    SkinColor,
}

impl AvatarSlot {
    pub const ALL: [Self; 15] = [
        Self::EyebrowColor,
        Self::EyebrowShape,
        Self::EyeColor,
        Self::FaceMarking0,
        Self::FaceMarking1,
        Self::FaceMarking2,
        Self::FaceMarking3,
        Self::MakeupLip,
        Self::MakeupEyeliner,
        Self::MakeupEyeshadow,
        Self::MakeupBlush,
        Self::HairColor,
        Self::HairStyle,
        Self::HeadStyle,
        Self::SkinColor,
    ];

    /// Slots que todo visual precisa ter.
    pub const REQUIRED: [Self; 2] = [Self::HeadStyle, Self::SkinColor];

    /// Valor de `Phoenix.EAvatarPresetType`.
    pub fn game_index(self) -> u8 {
        self as u8
    }

    pub fn from_game_index(index: u8) -> Option<Self> {
        Self::ALL.get(usize::from(index)).copied()
    }

    /// Rótulo para a interface.
    pub fn label(self) -> &'static str {
        match self {
            Self::EyebrowColor => "Cor das sobrancelhas",
            Self::EyebrowShape => "Formato das sobrancelhas",
            Self::EyeColor => "Cor dos olhos",
            Self::FaceMarking0 => "Marca facial 1",
            Self::FaceMarking1 => "Marca facial 2",
            Self::FaceMarking2 => "Marca facial 3",
            Self::FaceMarking3 => "Marca facial 4",
            Self::MakeupLip => "Batom",
            Self::MakeupEyeliner => "Delineador",
            Self::MakeupEyeshadow => "Sombra",
            Self::MakeupBlush => "Blush",
            Self::HairColor => "Cor do cabelo",
            Self::HairStyle => "Penteado",
            Self::HeadStyle => "Rosto",
            Self::SkinColor => "Tom de pele",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_indices_match_game_enum() {
        // Phoenix_struct.h: EYEBROWCOLOR = 0 ... SKINCOLOR = 14.
        assert_eq!(AvatarSlot::EyebrowColor.game_index(), 0);
        assert_eq!(AvatarSlot::HairStyle.game_index(), 12);
        assert_eq!(AvatarSlot::SkinColor.game_index(), 14);
        for (i, slot) in AvatarSlot::ALL.iter().enumerate() {
            assert_eq!(AvatarSlot::from_game_index(i as u8), Some(*slot));
        }
        assert_eq!(AvatarSlot::from_game_index(15), None);
    }
}
