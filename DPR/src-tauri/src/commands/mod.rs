//! 前端 `invoke` 得到的命令，按用途拆开。

pub(crate) mod chart;
pub(crate) mod check;
pub(crate) mod diag;
pub(crate) mod editor;
pub(crate) mod library;
pub(crate) mod misc;
pub(crate) mod update;

pub(crate) use chart::*;
pub(crate) use check::*;
pub(crate) use diag::*;
pub(crate) use editor::*;
pub(crate) use library::*;
pub(crate) use misc::*;
pub(crate) use update::*;
