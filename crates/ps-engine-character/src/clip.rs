//! Sampled animation clips (retargeted offline onto this rig) and their
//! playback helpers.
//!
//! A clip is a list of *keypoint* frames, not joint rotations: torso
//! rotations, plus the end point, the middle joint (knee / elbow) and the end
//! rotation of each limb relative to the hip / shoulder. The animator turns a
//! frame back into a [`Pose`](crate::rig::Pose) with its own two-bone IK, so
//! bone lengths and hitbox proportions never depend on the source skeleton.
//! Clips are in place (no root motion), game units, rig axes.
//!
//! The engine does not read files: the game deserialises [`Clip`] (RON) and
//! builds a [`ClipBank`]. Without a bank the animator stays fully procedural.

use bevy::math::{Quat, Vec3};
use serde::Deserialize;

/// One limb of a frame. Order in [`ClipFrame::l`]: leg L, leg R, arm L, arm R.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct ClipLimb {
    /// Ankle / wrist, relative to the hip / shoulder.
    pub end: [f32; 3],
    /// Knee / elbow, relative to the hip / shoulder.
    pub mid: [f32; 3],
    /// Foot rotation, or hand frame rotation (`rig::frame_rot` result).
    pub rot: [f32; 4],
}

#[derive(Clone, Debug, Deserialize)]
pub struct ClipFrame {
    /// Pelvis position.
    pub p: [f32; 3],
    /// Model-space rotation of pelvis, spine, chest, neck, head.
    pub r: [[f32; 4]; 5],
    pub l: [ClipLimb; 4],
}

/// Serialised clip (RON in `assets/animations/`).
#[derive(Clone, Debug, Deserialize)]
pub struct Clip {
    pub name: String,
    pub fps: f32,
    pub looped: bool,
    /// Ground speed (u/s) at which a gait clip does not slide its feet.
    #[serde(default)]
    pub speed: f32,
    /// Lowest ankle height reached by the clip (u), for ground contact.
    #[serde(default)]
    pub ground: f32,
    pub frames: Vec<ClipFrame>,
}

/// Blendable sample of a clip.
#[derive(Clone, Copy, Debug)]
pub struct Key {
    pub pelvis: Vec3,
    /// Pelvis, spine, chest, neck, head.
    pub rot: [Quat; 5],
    pub end: [Vec3; 4],
    pub mid: [Vec3; 4],
    pub end_rot: [Quat; 4],
    /// Vertical correction that puts the lowest foot on the ground.
    pub lift: f32,
}

impl Key {
    pub fn lerp(&self, o: &Key, t: f32) -> Key {
        if t <= 0.0 {
            return *self;
        }
        if t >= 1.0 {
            return *o;
        }
        let mut k = *self;
        k.pelvis = self.pelvis.lerp(o.pelvis, t);
        k.lift = self.lift + (o.lift - self.lift) * t;
        for i in 0..5 {
            k.rot[i] = self.rot[i].slerp(o.rot[i], t);
        }
        for i in 0..4 {
            k.end[i] = self.end[i].lerp(o.end[i], t);
            k.mid[i] = self.mid[i].lerp(o.mid[i], t);
            k.end_rot[i] = self.end_rot[i].slerp(o.end_rot[i], t);
        }
        k
    }
}

/// Ankle height of the rig standing on the ground (`rig::BIND`).
const ANKLE_Y: f32 = 3.4;

/// A clip ready to be sampled.
#[derive(Clone, Debug)]
pub struct KClip {
    keys: Vec<Key>,
    pub fps: f32,
    pub looped: bool,
    pub speed: f32,
}

fn v3(a: [f32; 3]) -> Vec3 {
    Vec3::from_array(a)
}
fn q4(a: [f32; 4]) -> Quat {
    Quat::from_xyzw(a[0], a[1], a[2], a[3]).normalize()
}

impl KClip {
    /// `None` for an empty clip or one with non-finite data.
    pub fn new(c: &Clip, grounded: bool) -> Option<KClip> {
        if c.frames.is_empty() || !c.fps.is_finite() || c.fps <= 0.0 {
            return None;
        }
        let lift = if grounded {
            (ANKLE_Y - c.ground).clamp(-1.5, 2.5)
        } else {
            0.0
        };
        let keys: Vec<Key> = c
            .frames
            .iter()
            .map(|f| Key {
                pelvis: v3(f.p),
                rot: f.r.map(q4),
                end: f.l.map(|l| v3(l.end)),
                mid: f.l.map(|l| v3(l.mid)),
                end_rot: f.l.map(|l| q4(l.rot)),
                lift,
            })
            .collect();
        let finite = keys.iter().all(|k| {
            k.pelvis.is_finite()
                && k.end.iter().chain(&k.mid).all(|v| v.is_finite())
                && k.rot.iter().chain(&k.end_rot).all(|q| q.is_finite())
        });
        finite.then_some(KClip {
            keys,
            fps: c.fps,
            looped: c.looped,
            speed: c.speed,
        })
    }

    /// Duration in seconds (a looped clip counts its closing interval).
    pub fn duration(&self) -> f32 {
        let n = self.keys.len() as f32;
        (if self.looped { n } else { (n - 1.0).max(1.0) }) / self.fps
    }

    /// Sample at normalised time `u` (looped: wraps; otherwise clamps).
    pub fn at_phase(&self, u: f32) -> Key {
        let n = self.keys.len();
        if n == 1 {
            return self.keys[0];
        }
        if self.looped {
            let f = u.rem_euclid(1.0) * n as f32;
            let i = (f.floor() as usize).min(n - 1);
            self.keys[i].lerp(&self.keys[(i + 1) % n], f - i as f32)
        } else {
            let f = u.clamp(0.0, 1.0) * (n - 1) as f32;
            let i = (f.floor() as usize).min(n - 2);
            self.keys[i].lerp(&self.keys[i + 1], f - i as f32)
        }
    }

    /// Sample at `t` seconds.
    pub fn at_time(&self, t: f32) -> Key {
        self.at_phase(t / self.duration())
    }

    pub fn first(&self) -> &Key {
        &self.keys[0]
    }
}

/// The clips an animator can use; every field is optional and the animator
/// falls back to its procedural motion for a missing one.
#[derive(Clone, Debug, Default)]
pub struct ClipBank {
    pub idle: Option<KClip>,
    pub walk: Option<KClip>,
    pub jog: Option<KClip>,
    pub crouch_idle: Option<KClip>,
    pub crouch_walk: Option<KClip>,
    pub air: Option<KClip>,
    pub land: Option<KClip>,
    pub hit: Option<KClip>,
    pub death: Option<KClip>,
    /// Support-hand motion of a reload, from the first frame.
    pub reload: Option<KClip>,
    /// Strike with the weapon hand.
    pub slash: Option<KClip>,
}

impl ClipBank {
    /// Builds a bank from named clips (`idle`, `walk`, `jog`, `crouch_idle`,
    /// `crouch_walk`, `jump_loop`, `jump_land`, `hit_chest`, `death`,
    /// `pistol_reload`, `blade_attack`). Unknown or invalid clips are ignored.
    pub fn from_clips(clips: &[Clip]) -> ClipBank {
        let get = |name: &str, grounded: bool| {
            clips
                .iter()
                .find(|c| c.name == name)
                .and_then(|c| KClip::new(c, grounded))
        };
        ClipBank {
            idle: get("idle", true),
            walk: get("walk", true),
            jog: get("jog", true),
            crouch_idle: get("crouch_idle", true),
            crouch_walk: get("crouch_walk", true),
            air: get("jump_loop", false),
            land: get("jump_land", false),
            hit: get("hit_chest", false),
            death: get("death", false),
            reload: get("pistol_reload", false),
            slash: get("blade_attack", false),
        }
    }

    /// Locomotion needs at least these.
    pub fn has_locomotion(&self) -> bool {
        self.idle.is_some() && self.walk.is_some() && self.jog.is_some()
    }
}
