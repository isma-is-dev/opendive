import DOMPurify from "dompurify";
import { marked } from "marked";
import hljs from "highlight.js/lib/common";
import "highlight.js/styles/github-dark-dimmed.css";

marked.setOptions({ gfm: true, breaks: true });

/** Render model output to sanitized HTML. Never trust model output as HTML. */
export function renderMarkdown(source: string): string {
  const raw = marked.parse(source ?? "", { async: false }) as string;
  const clean = DOMPurify.sanitize(raw, { USE_PROFILES: { html: true } });
  const template = document.createElement("template");
  template.innerHTML = clean;
  template.content.querySelectorAll("pre code").forEach((node) => {
    const el = node as HTMLElement;
    try {
      const result = hljs.highlightAuto(el.textContent ?? "");
      el.innerHTML = result.value;
      el.classList.add("hljs");
    } catch {
      /* keep plain text */
    }
  });
  template.content.querySelectorAll("a").forEach((a) => {
    a.setAttribute("target", "_blank");
    a.setAttribute("rel", "noopener noreferrer");
  });
  return template.innerHTML;
}

export function escapeHtml(text: string): string {
  return text.replace(/[&<>"']/g, (ch) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[ch] as string));
}