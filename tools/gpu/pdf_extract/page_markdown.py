# Copyright (C) The Infumap Authors
# SPDX-License-Identifier: AGPL-3.0-or-later


def page_section(number: int, markdown: str) -> str:
    """One page of output. Infumap splits pages on these 0-based markers."""
    return f"{{{number - 1}}}--------\n\n{markdown}"
