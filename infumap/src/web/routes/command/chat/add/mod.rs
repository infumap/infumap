// Copyright (C) The Infumap Authors
// This file is part of Infumap.
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU Affero General Public License as
// published by the Free Software Foundation, either version 3 of the
// License, or (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU Affero General Public License for more details.
//
// You should have received a copy of the GNU Affero General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

//! The `infumap_add` chat tool: a model adds notes, pages, composites, tables, ratings, links and dividers to the
//! user's pages and tables, and attachments to items.
//!
//! `spec` reads a call into specs and makes every check that needs no database. `plan` resolves the specs against the
//! database into the items to add and the result, with the checks that depend on where items go. `write` plans and
//! writes a call under one lock.

// Nothing outside the tests uses this until the tool is wired into chats.
#![allow(dead_code)]

mod plan;
mod spec;
mod write;

#[allow(unused_imports)]
pub(super) use plan::{AddPlan, Created, Grant, plan, problems_json};
#[allow(unused_imports)]
pub(super) use spec::{
  AddCall, Addition, ColumnSpec, Destination, NoteSpec, NoteStyle, PageSpec, Place, Problem, ProblemCode, Sort, Spec,
  SpecKind, TableSpec, parse_call,
};
#[allow(unused_imports)]
pub(super) use write::{Done, execute};
