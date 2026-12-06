use super::{AnimFloat, AnimVector, Matrix, Resource, Vector};
use macroquad::prelude::*;
use nalgebra::Rotation2;

#[derive(Clone, Default)]
pub struct Object {
    pub alpha: AnimFloat,
    pub scale: AnimVector,
    pub rotation: AnimFloat,
    pub translation: AnimVector,
}

impl Object {
    pub fn is_default(&self) -> bool {
        self.alpha.is_default()
            && self.scale.0.is_default()
            && self.scale.1.is_default()
            && self.rotation.is_default()
            && self.translation.0.is_default()
            && self.translation.1.is_default()
    }

    pub fn set_time(&mut self, time: f64) {
        self.alpha.set_time(time);
        self.scale.0.set_time(time);
        self.scale.1.set_time(time);
        self.rotation.set_time(time);
        self.translation.0.set_time(time);
        self.translation.1.set_time(time);
    }

    /// 沿时间轴整体翻转（见 [`Anim::reverse`]），`total` 是镜像轴的两倍。
    pub fn reverse(&mut self, total: f64) {
        self.alpha.reverse(total);
        self.scale.0.reverse(total);
        self.scale.1.reverse(total);
        self.rotation.reverse(total);
        self.translation.0.reverse(total);
        self.translation.1.reverse(total);
    }

    /// 几条动画里最晚的一个关键帧时刻，倒放选址用。
    pub fn max_time(&self) -> f64 {
        self.alpha
            .max_time()
            .max(self.scale.0.max_time())
            .max(self.scale.1.max_time())
            .max(self.rotation.max_time())
            .max(self.translation.0.max_time())
            .max(self.translation.1.max_time())
    }

    pub fn dead(&self) -> bool {
        self.alpha.dead()
            && self.scale.0.dead()
            && self.scale.1.dead()
            && self.rotation.dead()
            && self.translation.0.dead()
            && self.translation.1.dead()
    }

    pub fn now(&self, res: &Resource) -> Matrix {
        self.now_rotation().append_translation(&self.now_translation(res))
    }

    #[inline]
    pub fn now_rotation(&self) -> Matrix {
        Rotation2::new(self.rotation.now().to_radians()).to_homogeneous()
    }

    #[inline]
    pub fn now_translation(&self, res: &Resource) -> Vector {
        let mut tr = self.translation.now();
        tr.y /= res.aspect_ratio;
        tr
    }

    #[inline]
    pub fn now_alpha(&self) -> f32 {
        self.alpha.now_opt().unwrap_or(1.0)
    }

    #[inline]
    pub fn now_scale(&self) -> Matrix {
        Matrix::identity().append_nonuniform_scaling(&self.scale.now_with_def(1.0, 1.0))
    }

    pub fn now_scale_wrt_point(&self, scale_point: Vector) -> Matrix {
        let scale = self.scale.now_with_def(1.0, 1.0);
        Matrix::new_translation(&-scale_point)
            .append_nonuniform_scaling(&scale)
            .append_translation(&scale_point)
    }

    pub fn new_rotation_wrt_point(rot: Rotation2<f32>, pt: Vector) -> Matrix {
        let translation_back = Matrix::new_translation(&pt);
        let translation_to = Matrix::new_translation(&-pt);
        translation_back * rot.to_homogeneous() * translation_to
    }
}

#[derive(Default, Clone)]
pub struct CtrlObject {
    pub alpha: AnimFloat,
    pub size: AnimFloat,
    pub pos: AnimFloat,
    pub y: AnimFloat,
    /// rpe-next 的 `skewControl`：音符沿 X 方向的斜切量，单位是「每 RPE 单位的度数」
    /// （实际角度 = 音符 x 坐标 × 这个值），只有 Click / Flick / Drag 用，Hold 不切。
    pub skew: AnimFloat,
}

impl CtrlObject {
    pub fn set_height(&mut self, height: f64) {
        self.alpha.set_time(height);
        self.size.set_time(height);
        self.pos.set_time(height);
        self.y.set_time(height);
        self.skew.set_time(height);
    }

    /// 沿时间轴整体翻转（见 [`Anim::reverse`]），`total` 是镜像轴的两倍。
    pub fn reverse(&mut self, total: f64) {
        self.alpha.reverse(total);
        self.size.reverse(total);
        self.pos.reverse(total);
        self.y.reverse(total);
        self.skew.reverse(total);
    }

    /// 几条动画里最晚的一个关键帧时刻，倒放选址用。
    pub fn max_time(&self) -> f64 {
        self.alpha
            .max_time()
            .max(self.size.max_time())
            .max(self.pos.max_time())
            .max(self.y.max_time())
            .max(self.skew.max_time())
    }
}
