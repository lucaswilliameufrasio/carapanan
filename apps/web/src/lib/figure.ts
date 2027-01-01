const KNOWN = ['dona-zuzu', 'pernilongo', 'muricoca', 'mutuca', 'maruim', 'antenor'];

/** The drawing of an agent. An agent the operator created gets one of the six, always the same. */
export function figure(agent: string | null | undefined): number {
  const known = KNOWN.indexOf(agent ?? '');
  if (known >= 0) {
    return known;
  }
  let sum = 0;
  for (const character of agent ?? 'claude') {
    sum = (sum * 31 + (character.codePointAt(0) ?? 0)) % 9973;
  }
  return sum % KNOWN.length;
}
