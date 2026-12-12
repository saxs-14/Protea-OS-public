//! Bundled applications, one module per app.

use super::*;

mod browser;
mod settings;
mod notes;
mod calculator;
mod documents;
mod spreadsheet;
mod mmino;
mod files;
mod calendar;
mod devtools;
mod photos;
mod pdf_viewer;

pub(crate) use browser::*;
pub(crate) use settings::*;
pub(crate) use notes::*;
pub(crate) use calculator::*;
pub(crate) use documents::*;
pub(crate) use spreadsheet::*;
pub(crate) use mmino::*;
pub(crate) use files::*;
pub(crate) use calendar::*;
pub(crate) use devtools::*;
pub(crate) use photos::*;
pub(crate) use pdf_viewer::*;
