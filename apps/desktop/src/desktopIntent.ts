// Client-side map of whether a message should be handled by the desktop
// agent (deterministic intents + tool-calling planner) instead of plain chat.
// Keeping this heuristic in one place lets the main composer and the overlay
// share the same single-mode behaviour: ask anything, and action requests are
// executed instead of refused.

function fold(text: string): string {
  return text
    .trim()
    .toLowerCase()
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "")
    .replace(/^[¿¡]+/, "")
    .replace(/[.!?]+$/, "")
    .trim();
}

const BARE_SITE = /^(?:https?:\/\/\S+|(?:www\.)?[a-z0-9-]+(?:\.[a-z0-9-]+)+(?:\/\S*)?|infojobs|linkedin|google|youtube|github|gmail|outlook|instagram|facebook|whatsapp|amazon|wikipedia|stackoverflow|chatgpt|opencode|mercadolibre|idealista|milanuncios|twitter)$/i;

const ACTION_PREFIX = /^(?:(?:por favor|please)\s+)?(?:(?:puedes|podrias|me puedes|can you|could you|would you)\s+)?(?:(?:abre(?:me)?|abrir|open|launch|inicia|arranca|cierra|close|ve(?:te)?\s+a(?:l)?|entra(?:r)?|metete|navega|ir\s+a|busca(?:me)?|buscar|search|find|localiza|encuentra|enfoca|focus|mueve|move|maximiza|minimiza|redimensiona|resize|cambia\s+el\s+tamano|lee|read|lista|list|escribe|write|type|haz\s+clic|haz\s+click|click|pulsa|press|arrastra|drag|desplaza|scroll|selecciona|select|copia|copy|pega|paste|guarda|save|crea|create|borra|elimina|delete|ejecuta|run|organiza|descarga|download|reproduce|play|pausa|pause|sube\s+el\s+volumen|baja\s+el\s+volumen|silencia|mute|toma\s+una\s+captura|screenshot|quita|pon|agrega|anade))\b/i;

const SCREEN_QUERY = /\b(que ventanas|ventanas tengo|what windows|lee (la|lo que aparece en) pantalla|read (the )?screen|portapapeles|clipboard|cuanta memoria|system info|que procesos|lista los procesos|list (running )?processes)\b/i;

export function looksLikeDesktopAction(text: string): boolean {
  const value = fold(text);
  if (!value) return false;
  return ACTION_PREFIX.test(value) || SCREEN_QUERY.test(value) || BARE_SITE.test(value);
}
