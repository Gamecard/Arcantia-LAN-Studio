//! Locomoção dos bonecos: qual animação tocar e em que ritmo.
//!
//! Os NPCs do jogo não se animam pela velocidade (conferido no jogo: sem a IA dona deles, ficam
//! em pose fixa). Para bonecos humanos tocamos a animação direto na malha ([`Clip`]). Para os
//! demais (criaturas) escrevemos velocidade e modo no `CharacterMovementComponent`, que alguns
//! Animation Blueprints leem. Tudo aqui é puro; a escrita fica em `game::ue_bridge`.

use std::time::Instant;

use arcantia_protocol::{EntityAction, MovementMode, PlayerState, Vec3, state_flags};

/// Valores de `EMovementMode` (Engine, conferidos no dump: `Enum Engine.EMovementMode`).
pub mod movement_mode {
    pub const NONE: u8 = 0;
    pub const WALKING: u8 = 1;
    pub const FALLING: u8 = 3;
    pub const SWIMMING: u8 = 4;
    pub const FLYING: u8 = 5;
}

/// Animação de corpo inteiro de um boneco humano.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Clip {
    Idle,
    Walk,
    Jog,
    Sprint,
    Fall,
    Swim,
    Cast,
    BroomFly,
    Dodge,
    CrouchIdle,
    CrouchWalk,
    MountRide,
}

impl Clip {
    pub const ALL: [Self; 12] = [
        Self::Idle,
        Self::Walk,
        Self::Jog,
        Self::Sprint,
        Self::Fall,
        Self::Swim,
        Self::Cast,
        Self::BroomFly,
        Self::Dodge,
        Self::CrouchIdle,
        Self::CrouchWalk,
        Self::MountRide,
    ];

    /// Bevorzugte Asset-Kandidaten (Reihenfolge = Priorität).
    ///
    /// Für `Clip::Idle` bevorzugen wir die entspannte Steh-Schleife (`Hu_BM_Idle_Casual_Loop_anm`
    /// bzw. die Schüler-Steh-Loops) statt `Hu_BM_RF_Idle_anm` (vorgestellter Fuß / „will gleich
    /// losgehen“-Bereitschaftshaltung). `Hu_BM_RF_Idle_anm` bleibt letzter Fallback.
    pub fn assets(self) -> &'static [&'static str] {
        match self {
            Self::Idle => &[
                "Hu_BM_Idle_Casual_Loop_anm",
                "StuM_BM_Idle_Loop_Stand_v02_anm",
                "StuF_BM_Idle_Loop_Stand_anm",
                "Hu_HUD_Idle_Casual_Loop_anm",
                "Hu_BM_RF_Idle_anm",
            ],
            Self::Walk => &["Hu_BM_Walk_Loop_Fwd_anm"],
            Self::Jog => &["Hu_BM_Jog_Loop_Fwd_anm"],
            Self::Sprint => &["Hu_BM_Sprint_Loop_Fwd_anm"],
            Self::Fall => &["Hu_BM_Jump_Fall_anm"],
            Self::Swim => &["Hu_Swim_Idle_anm"],
            Self::Cast => &[
                "Hu_Cmbt_Atk_Cast_Fwd_Lht_01_anm",
                "Hu_Cmbt_Atk_Cast_Fwd_01_anm",
                "Hu_Cmbt_Atk_Cast_Fwd_Lht_02_anm",
                "Hu_Cmbt_Atk_Cast_Fwd_Lht_03_anm",
            ],
            Self::BroomFly => &[
                "Hu_Broom_Fly_Loop_anm",
                "Hu_HoverBroom_Fly_Loop_anm",
                "Hu_Broom_Idle_Loop_anm",
            ],
            Self::Dodge => &[
                "Hu_Cmbt_Ddge_Roll_Fwd_anm",
                "Hu_Cmbt_Dodge_Roll_Fwd_anm",
                "Hu_Cmbt_Dodge_Fwd_anm",
                "Hu_BM_Dodge_Roll_Fwd_anm",
            ],
            Self::CrouchIdle => &[
                "Hu_BM_Crouch_Idle_Loop_anm",
                "Hu_Stealth_Idle_Loop_anm",
                "Hu_BM_Stealth_Idle_Loop_anm",
            ],
            Self::CrouchWalk => &[
                "Hu_BM_Crouch_Walk_Loop_Fwd_anm",
                "Hu_Stealth_Walk_Loop_Fwd_anm",
                "Hu_BM_Stealth_Walk_Loop_Fwd_anm",
            ],
            Self::MountRide => &[
                "Hu_Mount_Idle_Loop_anm",
                "Hu_Hippogriff_Idle_Loop_anm",
                "Hu_Graphorn_Idle_Loop_anm",
            ],
        }
    }

    /// Bevorzugter Asset-Name (erster Kandidat).
    pub fn asset(self) -> &'static str {
        self.assets()[0]
    }
}

/// O que aplicar no boneco neste quadro.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PuppetMotion {
    /// Velocidade (cm/s) escrita em `MovementComponent.Velocity`.
    pub velocity: Vec3,
    /// Valor de `EMovementMode` escrito em `CharacterMovementComponent.MovementMode`.
    pub movement_mode: u8,
    /// Animação (bonecos humanos) e ritmo dela (1 = normal).
    pub clip: Clip,
    pub rate: f32,
}

impl PuppetMotion {
    /// De pé, parado.
    pub const STILL: Self = Self {
        velocity: Vec3::ZERO,
        movement_mode: movement_mode::WALKING,
        clip: Clip::Idle,
        rate: 1.0,
    };
}

/// Ritmo da animação para os pés acompanharem a velocidade real.
fn rate_for(speed: f32, nominal: f32) -> f32 {
    if speed < 1.0 {
        1.0
    } else {
        (speed / nominal).clamp(0.5, 1.45)
    }
}

/// Velocidades nominais (cm/s) quando o estado não traz velocidade (ex.: entidades).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NominalSpeeds {
    pub walk: f32,
    pub jog: f32,
    pub sprint: f32,
}

impl Default for NominalSpeeds {
    fn default() -> Self {
        Self {
            walk: 150.0,
            jog: 400.0,
            sprint: 650.0,
        }
    }
}

fn mode_for(movement: MovementMode) -> u8 {
    use movement_mode as m;
    match movement {
        MovementMode::Idle | MovementMode::Walk | MovementMode::Jog | MovementMode::Sprint => {
            m::WALKING
        }
        MovementMode::Jump | MovementMode::Fall => m::FALLING,
        MovementMode::Swim => m::SWIMMING,
        MovementMode::Fly | MovementMode::Mounted => m::FLYING,
    }
}

/// Locomoção de um jogador remoto a partir do estado interpolado.
pub fn player_motion(state: &PlayerState, speeds: &NominalSpeeds) -> PuppetMotion {
    let mut velocity = state.velocity;
    if state.movement == MovementMode::Idle {
        velocity = Vec3::new(0.0, 0.0, 0.0);
    } else if velocity.distance(Vec3::ZERO) < 1.0 {
        // Estado sem velocidade (cliente antigo): usa a velocidade nominal na direção do yaw.
        let nominal = match state.movement {
            MovementMode::Walk => speeds.walk,
            MovementMode::Jog => speeds.jog,
            MovementMode::Sprint => speeds.sprint,
            _ => 0.0,
        };
        let yaw = state.rotation.yaw.to_radians();
        velocity = Vec3::new(yaw.cos() * nominal, yaw.sin() * nominal, 0.0);
    }
    let on_mount = (state.flags & state_flags::ON_MOUNT) != 0;
    let creature_mount = on_mount && (state.flags & state_flags::MOUNT_CREATURE_MASK) != 0;
    // Besenflug gilt NUR, wenn der Spieler tatsächlich auf einem Besen-Mount sitzt (`ON_MOUNT`
    // ohne `MOUNT_CREATURE_MASK`). Zu Fuß gesetztes `MOVE_Flying` (beim Dodge/Klettern) darf
    // niemals einen Besen spawnen!
    let broom_flying = on_mount && !creature_mount && (state.flags & state_flags::FLYING) != 0;
    let dodging = (state.flags & state_flags::DODGING) != 0;
    let stealth_or_crouch =
        (state.flags & (state_flags::CROUCHING | state_flags::STEALTH)) != 0;

    let speed = velocity.x.hypot(velocity.y);
    let (clip, rate, movement_mode_val) = if broom_flying {
        (
            Clip::BroomFly,
            rate_for(speed, speed.max(400.0)),
            movement_mode::FLYING,
        )
    } else if creature_mount {
        let mode_val = if (state.flags & state_flags::FLYING) != 0 {
            movement_mode::FLYING
        } else {
            movement_mode::WALKING
        };
        (Clip::MountRide, 1.0, mode_val)
    } else if dodging {
        (Clip::Dodge, 1.15, movement_mode::WALKING)
    } else if stealth_or_crouch {
        if speed < 18.0 {
            (Clip::CrouchIdle, 1.0, movement_mode::WALKING)
        } else {
            (
                Clip::CrouchWalk,
                rate_for(speed, speeds.walk).clamp(0.65, 1.3),
                movement_mode::WALKING,
            )
        }
    } else {
        let (c, nominal) = match state.movement {
            MovementMode::Walk => (Clip::Walk, speeds.walk),
            MovementMode::Jog => (Clip::Jog, speeds.jog),
            MovementMode::Sprint => (Clip::Sprint, speeds.sprint),
            MovementMode::Jump | MovementMode::Fall => (Clip::Fall, speed),
            MovementMode::Swim => (Clip::Swim, speed),
            MovementMode::Fly => {
                // Zu Fuß gemeldetes `Fly` (z. B. Kanten-Mantle/Sprung) -> kein Besen!
                if speed >= speeds.jog * 0.7 {
                    (Clip::Jog, speeds.jog)
                } else if speed >= 20.0 {
                    (Clip::Walk, speeds.walk)
                } else {
                    (Clip::Idle, speed)
                }
            }
            MovementMode::Idle | MovementMode::Mounted => (Clip::Idle, speed),
        };
        let mode_val = if state.movement == MovementMode::Fly {
            movement_mode::WALKING
        } else {
            mode_for(state.movement)
        };
        (c, rate_for(speed, nominal), mode_val)
    };
    PuppetMotion {
        velocity,
        movement_mode: movement_mode_val,
        clip,
        rate,
    }
}

/// Estima a velocidade de algo que só tem posições (entidades) a partir de amostras
/// sucessivas, com suavização exponencial.
#[derive(Debug, Default, Clone)]
pub struct VelocityEstimator {
    last: Option<(Instant, Vec3)>,
    velocity: Vec3,
}

impl VelocityEstimator {
    /// Fator de suavização (0 = ignora a amostra nova, 1 = sem suavização).
    const SMOOTHING: f32 = 0.35;

    pub fn update(&mut self, at: Instant, position: Vec3) -> Vec3 {
        if let Some((t0, p0)) = self.last {
            let dt = at.saturating_duration_since(t0).as_secs_f32();
            if dt > 0.0001 {
                let raw = Vec3::new(
                    (position.x - p0.x) / dt,
                    (position.y - p0.y) / dt,
                    (position.z - p0.z) / dt,
                );
                // Teleporte (reaparecimento, correção do servidor): não vira velocidade.
                if raw.distance(Vec3::ZERO) > 3_000.0 {
                    self.velocity = Vec3::ZERO;
                } else {
                    self.velocity = self.velocity.lerp(raw, Self::SMOOTHING);
                }
            }
        }
        self.last = Some((at, position));
        self.velocity
    }
}

/// Locomoção de uma entidade (criatura/NPC).
pub fn entity_motion(action: EntityAction, estimated_velocity: Vec3) -> PuppetMotion {
    match action {
        EntityAction::Move | EntityAction::Return => {
            let speeds = NominalSpeeds::default();
            let speed = estimated_velocity.x.hypot(estimated_velocity.y);
            let (clip, nominal) = if speed > (speeds.walk + speeds.jog) / 2.0 {
                (Clip::Jog, speeds.jog)
            } else {
                (Clip::Walk, speeds.walk)
            };
            PuppetMotion {
                velocity: estimated_velocity,
                movement_mode: movement_mode::WALKING,
                clip,
                rate: rate_for(speed, nominal),
            }
        }
        EntityAction::Idle => PuppetMotion::STILL,
        EntityAction::Attack => PuppetMotion {
            clip: Clip::Cast,
            ..PuppetMotion::STILL
        },
        // Parado no lugar (a animação congela) até o servidor retirar o corpo.
        EntityAction::Dead => PuppetMotion {
            movement_mode: movement_mode::NONE,
            rate: 0.0,
            ..PuppetMotion::STILL
        },
    }
}

/// Yaw (graus, convenção do UE: 0 = +X, 90 = +Y) de `from` olhando para `to`. Sem
/// distância horizontal, devolve `fallback`.
pub fn yaw_towards(from: Vec3, to: Vec3, fallback: f32) -> f32 {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    if dx.abs() < 0.01 && dy.abs() < 0.01 {
        return fallback;
    }
    dy.atan2(dx).to_degrees()
}

/// Quaternion `[x, y, z, w]` de uma rotação só em yaw (graus), como `FRotator::Quaternion`
/// do UE com pitch = roll = 0.
pub fn yaw_quat(yaw_degrees: f32) -> [f32; 4] {
    let half = yaw_degrees.to_radians() * 0.5;
    [0.0, 0.0, half.sin(), half.cos()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use arcantia_protocol::Rot3;
    use std::time::Duration;

    #[test]
    fn idle_has_no_velocity_and_air_states_fall() {
        let s = PlayerState {
            velocity: Vec3::new(300.0, 0.0, 0.0),
            movement: MovementMode::Idle,
            ..Default::default()
        };
        let m = player_motion(&s, &NominalSpeeds::default());
        assert_eq!(m.velocity, Vec3::ZERO);
        assert_eq!(m.movement_mode, movement_mode::WALKING);

        let jump = PlayerState {
            velocity: Vec3::new(0.0, 0.0, 400.0),
            movement: MovementMode::Jump,
            ..Default::default()
        };
        assert_eq!(
            player_motion(&jump, &NominalSpeeds::default()).movement_mode,
            movement_mode::FALLING
        );
        let swim = PlayerState {
            movement: MovementMode::Swim,
            ..Default::default()
        };
        assert_eq!(
            player_motion(&swim, &NominalSpeeds::default()).movement_mode,
            movement_mode::SWIMMING
        );
        let broom = PlayerState {
            movement: MovementMode::Fly,
            flags: state_flags::FLYING | state_flags::ON_MOUNT,
            ..Default::default()
        };
        let broom_motion = player_motion(&broom, &NominalSpeeds::default());
        assert_eq!(broom_motion.movement_mode, movement_mode::FLYING);
        assert_eq!(broom_motion.clip, Clip::BroomFly);

        // Zu Fuß gesetztes `MovementMode::Fly` OHNE `ON_MOUNT` (z. B. Dodge/Mantle) darf KEINEN Besen auslösen!
        let foot_fly = PlayerState {
            movement: MovementMode::Fly,
            velocity: Vec3::new(350.0, 0.0, 0.0),
            flags: 0,
            ..Default::default()
        };
        let foot_motion = player_motion(&foot_fly, &NominalSpeeds::default());
        assert_eq!(foot_motion.movement_mode, movement_mode::WALKING);
        assert_ne!(foot_motion.clip, Clip::BroomFly);

        // Ausweich-Rolle, Schleich-Modus und Reittier:
        let dodge = PlayerState {
            flags: state_flags::DODGING,
            ..Default::default()
        };
        assert_eq!(player_motion(&dodge, &NominalSpeeds::default()).clip, Clip::Dodge);

        let stealth = PlayerState {
            movement: MovementMode::Walk,
            velocity: Vec3::new(120.0, 0.0, 0.0),
            flags: state_flags::STEALTH | state_flags::CROUCHING,
            ..Default::default()
        };
        assert_eq!(
            player_motion(&stealth, &NominalSpeeds::default()).clip,
            Clip::CrouchWalk
        );

        let hippo = PlayerState {
            movement: MovementMode::Mounted,
            flags: state_flags::ON_MOUNT | state_flags::MOUNT_HIPPOGRIFF,
            ..Default::default()
        };
        assert_eq!(
            player_motion(&hippo, &NominalSpeeds::default()).clip,
            Clip::MountRide
        );
    }

    #[test]
    fn missing_velocity_uses_nominal_speed_along_yaw() {
        let s = PlayerState {
            rotation: Rot3::new(0.0, 90.0, 0.0),
            movement: MovementMode::Jog,
            ..Default::default()
        };
        let m = player_motion(&s, &NominalSpeeds::default());
        assert!(m.velocity.x.abs() < 0.01);
        assert!((m.velocity.y - 400.0).abs() < 0.01);
    }

    #[test]
    fn estimator_smooths_and_ignores_teleports() {
        let t0 = Instant::now();
        let mut e = VelocityEstimator::default();
        assert_eq!(e.update(t0, Vec3::ZERO), Vec3::ZERO);
        let mut v = Vec3::ZERO;
        for i in 1..=20 {
            v = e.update(
                t0 + Duration::from_millis(100 * i),
                Vec3::new(20.0 * i as f32, 0.0, 0.0),
            );
        }
        assert!((v.x - 200.0).abs() < 5.0, "{v:?}");
        let v = e.update(
            t0 + Duration::from_millis(2_100),
            Vec3::new(90_000.0, 0.0, 0.0),
        );
        assert_eq!(v, Vec3::ZERO);
    }

    #[test]
    fn dead_entities_stop() {
        let m = entity_motion(EntityAction::Dead, Vec3::new(100.0, 0.0, 0.0));
        assert_eq!(m.velocity, Vec3::ZERO);
        assert_eq!(m.movement_mode, movement_mode::NONE);
        let m = entity_motion(EntityAction::Move, Vec3::new(100.0, 0.0, 0.0));
        assert_eq!(m.velocity.x, 100.0);
    }

    #[test]
    fn yaw_helpers() {
        let o = Vec3::ZERO;
        assert!((yaw_towards(o, Vec3::new(10.0, 0.0, 0.0), 5.0)).abs() < 1e-3);
        assert!((yaw_towards(o, Vec3::new(0.0, 10.0, 0.0), 5.0) - 90.0).abs() < 1e-3);
        assert_eq!(yaw_towards(o, Vec3::new(0.0, 0.0, 50.0), 5.0), 5.0);
        let q = yaw_quat(180.0);
        assert!(q[2] > 0.999 && q[3].abs() < 1e-3);
        let q = yaw_quat(0.0);
        assert_eq!(q, [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn clip_follows_movement_and_speed() {
        let state = |movement, speed| PlayerState {
            velocity: Vec3::new(speed, 0.0, 0.0),
            movement,
            ..Default::default()
        };
        let speeds = NominalSpeeds::default();
        let jog = player_motion(&state(MovementMode::Jog, speeds.jog), &speeds);
        assert_eq!((jog.clip, jog.rate), (Clip::Jog, 1.0));
        let slow = player_motion(&state(MovementMode::Walk, 10.0), &speeds);
        assert_eq!((slow.clip, slow.rate), (Clip::Walk, 0.5));
        let idle = player_motion(&state(MovementMode::Idle, 300.0), &speeds);
        assert_eq!((idle.clip, idle.rate), (Clip::Idle, 1.0));

        let chase = entity_motion(EntityAction::Move, Vec3::new(400.0, 0.0, 0.0));
        assert_eq!(chase.clip, Clip::Jog);
        assert_eq!(entity_motion(EntityAction::Dead, Vec3::ZERO).rate, 0.0);

        assert_eq!(Clip::Idle.asset(), "Hu_BM_Idle_Casual_Loop_anm");
        assert!(Clip::Idle.assets().contains(&"Hu_BM_RF_Idle_anm"));
    }
}
