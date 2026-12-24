// SPDX-License-Identifier: MIT

mod artwork;
mod colors;
mod imports;

use super::super::{AppearancePaths, tests::ONE_BLUE_PIXEL_PNG};
use crate::{
    ErrorKind,
    dispatch::{format_human, run_json},
};
use serde_json::json;
use std::fs;
