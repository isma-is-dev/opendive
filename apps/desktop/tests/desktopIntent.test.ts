import test from "node:test";
import assert from "node:assert/strict";
import { looksLikeDesktopAction } from "../src/desktopIntent.ts";

test("action requests in Spanish and English route to the desktop agent", () => {
  for (const text of [
    "Abre infojobs",
    "ábreme el bloc de notas",
    "metete en infojobs",
    "métete en infojobs y busca ofertas",
    "Abre Firefox y busca una receta de tortilla",
    "Busca mi currículum en Descargas",
    "¿Qué ventanas tengo abiertas?",
    "Lee lo que aparece en pantalla",
    "haz clic en el botón de guardar",
    "Can you open chrome and search for weather?",
    "cierra la ventana",
    "LinkedIn.",
    "infojobs.net",
    "https://www.linkedin.com/in/ismadev/",
  ]) {
    assert.equal(looksLikeDesktopAction(text), true, text);
  }
});

test("plain questions and small talk stay in chat", () => {
  for (const text of [
    "hola",
    "¿Qué es Rust?",
    "Explícame la arquitectura hexagonal con un ejemplo",
    "¿Cómo abro un archivo en Windows?",
    "what is the capital of France?",
    "",
  ]) {
    assert.equal(looksLikeDesktopAction(text), false, text);
  }
});
