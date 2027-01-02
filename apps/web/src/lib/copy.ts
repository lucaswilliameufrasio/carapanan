/** Copy a text. Outside https the browser has no clipboard, and only a selection can be copied. */
export async function copy(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const field = document.createElement('textarea');
    field.value = text;
    field.readOnly = true;
    field.style.cssText = 'position:fixed;top:0;left:0;opacity:0';
    const before = document.activeElement;
    // An open dialog takes the focus from everything outside it.
    (document.querySelector('dialog[open]') ?? document.body).append(field);
    field.focus({ preventScroll: true });
    field.select();
    const copied = document.execCommand('copy');
    field.remove();
    if (before instanceof HTMLElement) {
      before.focus({ preventScroll: true });
    }
    return copied;
  }
}
