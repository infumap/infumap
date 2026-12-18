/*
  Copyright (C) The Infumap Authors
  This file is part of Infumap.

  This program is free software: you can redistribute it and/or modify
  it under the terms of the GNU Affero General Public License as
  published by the Free Software Foundation, either version 3 of the
  License, or (at your option) any later version.

  This program is distributed in the hope that it will be useful,
  but WITHOUT ANY WARRANTY; without even the implied warranty of
  MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
  GNU Affero General Public License for more details.

  You should have received a copy of the GNU Affero General Public License
  along with this program.  If not, see <https://www.gnu.org/licenses/>.
*/

import { Component } from "solid-js";
import { compositeMoveOutHandleGeometry } from "../../layout/composite-move-out";
import type { VisualElementPath } from "../../layout/visual-element";
import { BoundingBox } from "../../util/geometry";


interface CompositeMoveOutHandleProps {
  boundsPx: BoundingBox,
  active?: boolean,
  vePath?: VisualElementPath,
}

export const CompositeMoveOutHandle: Component<CompositeMoveOutHandleProps> = (props: CompositeMoveOutHandleProps) => {
  // The grip spans the full item, including offscreen content. A long chat answer can have thousands
  // of dots, so tile one dot instead of mounting a DOM element for each one on hover.
  const gripStyle = () => {
    const { gripBoundsPx: grip, dotRadiusPx: radius, dotStepPx: step } = compositeMoveOutHandleGeometry(props.boundsPx);
    return `left: ${grip.x}px; top: ${grip.y}px; width: ${grip.w}px; height: ${grip.h}px; ` +
      `background: radial-gradient(circle at ${radius}px ${radius}px, currentColor ${radius - 0.5}px, transparent ${radius + 0.5}px) ` +
      `0 0 / ${step}px ${step}px repeat;`;
  };

  return (
    <div class="absolute pointer-events-none"
      data-infumap-composite-move-out-path={props.vePath}
      style={`left: ${props.boundsPx.x}px; top: ${props.boundsPx.y}px; width: ${props.boundsPx.w}px; height: ${props.boundsPx.h}px;`}>
      <div class="absolute inset-0 rounded bg-neutral-200 transition-opacity duration-100"
        style={`opacity: ${props.active ? 1 : 0};`} />
      <div class={props.active ? "absolute text-neutral-600" : "absolute text-neutral-400 opacity-70"}
        style={gripStyle()} />
    </div>
  );
};
