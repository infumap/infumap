/* Copyright (C) The Infumap Authors. SPDX-License-Identifier: AGPL-3.0-or-later */

import { createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { server, type ChatStorageStatus } from "../../server";
import type { Uid } from "../../util/uid";

const indicators = {
  local: { icon: "bi-cloud-slash", text: "Stored only on this server. Infumap will leave it here unless you send another message in this chat." },
  deferred: { icon: "bi-cloud-slash", text: "Stored only on this server. Sending the first message in a new chat will upload this one." },
  daily: { icon: "bi-cloud-slash", text: "The latest changes are only on this server. Infumap will upload them during the next daily update or on server restart." },
  pending: { icon: "bi-cloud-arrow-up", text: "Upload pending. The latest changes are only on this server until the upload finishes." },
  failed: { icon: "bi-exclamation-triangle-fill", text: "Upload failed. The latest changes are only on this server. Infumap retries older chats daily and on server restart." },
  published: { icon: "bi-cloud-check", text: "The latest transcript is saved in the configured object stores." },
  unknown: { icon: "bi-question-circle", text: "Chat storage status unavailable." },
};

export function ChatStorageIndicator(props: { id: Uid, revision: number, active: boolean }) {
  const [status, setStatus] = createSignal<ChatStorageStatus | "unknown">("unknown");
  const indicator = () => indicators[status()];
  // Streaming changes the runtime frequently. Only a new revision or the end of a turn
  // warrants another request. A different tab may also have started a new conversation.
  const chatId = createMemo(() => props.id);
  const revision = createMemo(() => props.revision);
  const running = createMemo(() => props.active);
  let previousId: Uid | undefined;
  let refreshOnHover: (() => void) | undefined;
  createEffect(() => {
    const id = chatId();
    const active = running();
    revision();
    if (previousId != id) { setStatus("unknown"); }
    previousId = id;
    let disposed = false;
    let checking = false;
    let timer: number | undefined;
    const refresh = async () => {
      if (checking || document.hidden) { return; }
      window.clearTimeout(timer);
      checking = true;
      const next = await server.chatStorage(id).catch(() => "unknown" as const);
      checking = false;
      if (disposed) { return; }
      setStatus(next);
      if (!active && next == "pending") { timer = window.setTimeout(refresh, 2000); }
    };
    // A daily upload can finish while this chat stays open. Check on hover to avoid polling all day.
    refreshOnHover = refresh;
    void refresh();
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", refresh);
    onCleanup(() => {
      disposed = true;
      window.clearTimeout(timer);
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", refresh);
    });
  });
  return (
    <span role="img" title={indicator().text} aria-label={indicator().text} onMouseEnter={() => refreshOnHover?.()}
      class="flex shrink-0 items-center text-[13px] leading-5"
      classList={{ "text-amber-700": status() == "failed", "text-[#999]": status() != "failed" }}>
      <i class={indicator().icon} aria-hidden="true" />
    </span>
  );
}
