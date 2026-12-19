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

//! Model requests and tool execution shared by chat and background work.
//! Callers supply the tools, permissions, progress reporting and durable records.

pub(crate) mod backend;
mod completion;
mod logging;
pub(crate) mod mcp;
mod privacy;
pub(crate) use privacy::{PrivacyReview, ReviewApproval, ReviewContext};
mod response_info;
pub(crate) use response_info::ResponseInfo;
mod tool_loop;
mod tools;

pub(crate) use completion::*;
#[cfg(test)]
pub(crate) use logging::llm_request_log_value;
pub(crate) use logging::{LLM_LOG_ENABLED, reset_llm_log};
pub(crate) use tool_loop::{RunLog, ToolLoop, run_with_tools};
pub(crate) use tools::{CallCounts, ToolHost, Tools, tool_call_arguments_value};
