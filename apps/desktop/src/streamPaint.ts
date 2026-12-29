// One write per display frame, even when a local model emits many small tokens.
// Resolve the live node at paint time: the view may have changed since the delta.
export function streamPainter(
  current: () => { messageId: string; text: string } | null,
  container: string,
  attribute: string,
  body: string,
): () => void {
  let queued = false;
  return () => {
    if (queued) return;
    queued = true;
    requestAnimationFrame(() => {
      queued = false;
      const stream = current();
      const box = document.querySelector<HTMLElement>(container);
      if (!stream || !box) return;
      const node = box.querySelector<HTMLElement>(`[${attribute}="${CSS.escape(stream.messageId)}"] ${body}`);
      if (!node) return;
      const follow = nearBottom(box);
      node.textContent = stream.text;
      if (follow) box.scrollTop = box.scrollHeight;
    });
  };
}

export function nearBottom(box: HTMLElement): boolean {
  return box.scrollHeight - box.clientHeight - box.scrollTop < 48;
}
