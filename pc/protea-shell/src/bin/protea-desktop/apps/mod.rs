//! Bundled applications, one module per app.

use super::*;

mod browser;
mod calculator;
mod calendar;
mod devtools;
mod documents;
mod files;
mod mmino;
mod notes;
mod pdf_viewer;
mod photos;
mod settings;
mod spreadsheet;

pub(crate) use browser::*;
pub(crate) use calculator::*;
pub(crate) use calendar::*;
pub(crate) use devtools::*;
pub(crate) use documents::*;
pub(crate) use files::*;
pub(crate) use mmino::*;
pub(crate) use notes::*;
pub(crate) use pdf_viewer::*;
pub(crate) use photos::*;
pub(crate) use settings::*;
pub(crate) use spreadsheet::*;
