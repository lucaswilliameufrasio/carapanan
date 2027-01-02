import { expect, type Page, test } from '@playwright/test';
import { card, computer } from './computer';

const SIZES = [
  [1440, 900],
  [844, 390],
  [667, 320],
  [390, 844],
  [360, 640],
] as const;

/** Nothing is wider than the screen. */
async function fits(page: Page, name: string) {
  const wide = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
  expect(wide, name).toBeLessThanOrEqual(0);
}

test('every screen fits in every size', async ({ page }) => {
  await computer(page);
  for (const path of [
    '/',
    '/cards',
    '/cards/3',
    '/agentes',
    '/sessoes',
    '/resumo',
    '/atividade',
    '/dispositivos',
    '/aparencia',
  ]) {
    await page.goto(path);
    for (const [width, height] of SIZES) {
      await page.setViewportSize({ width, height });
      await expect(page.locator('h1')).toBeVisible();
      await fits(page, `${path} ${width}x${height}`);
      // The last thing on the page can be reached, clear of the menu below it.
      await page.locator('main :is(a, button, input)').last().click({ trial: true });
    }
  }
});

test('turning the phone keeps the draft, the end of the talk and the way to answer', async ({
  page,
}) => {
  const fake = await computer(page);
  await page.goto('/sessoes/7');
  const draft = page.getByRole('textbox', { name: 'Mensagem' });
  await draft.fill('Um rascunho');
  fake.talk.state = 'waiting';
  fake.talk.permissions = [{ id: 'p', tool: 'Bash', detail: 'npm test' }];
  await fake.show();
  for (const [width, height] of [...SIZES.slice(1), SIZES[1]]) {
    await page.setViewportSize({ width, height });
    await expect(draft).toHaveValue('Um rascunho');
    await expect(draft).toBeInViewport({ ratio: 1 });
    await expect(page.getByRole('button', { name: 'Permitir uma vez' })).toBeInViewport({
      ratio: 1,
    });
    await expect(page.getByRole('button', { name: 'Enviar agora' })).toBeInViewport({ ratio: 1 });
    await expect(page.getByRole('button', { name: 'Fim', exact: true })).toBeHidden();
    await fits(page, `${width}x${height}`);
  }
});

test('a card is approved after it is read', async ({ page }) => {
  const fake = await computer(page);
  await page.goto('/');
  await expect(page.getByText('O limite é 10 ou 15 minutos?')).toBeVisible();
  await page.getByRole('link', { name: 'Ler e aprovar' }).click();
  await expect(page.getByText('Pedido <b>completo</b>')).toBeVisible();
  await page.getByRole('button', { name: 'Aprovar card' }).click();
  await expect.poll(() => fake.sent).toEqual([{ path: 'cards/3/approve', body: {} }]);
});

test('an answer sends the card back with the guidance', async ({ page }) => {
  const fake = await computer(page);
  await page.goto('/cards/2');
  await page.getByRole('button', { name: 'Responder' }).click();
  await page.getByLabel('Orientação').fill('Use 15');
  await page.getByRole('button', { name: 'Enviar' }).click();
  await expect(page.getByRole('dialog')).toBeHidden();
  expect(fake.sent).toEqual([{ path: 'cards/2/retry', body: { message: 'Use 15' } }]);
});

test('a message is queued, sent now or kept when the computer is away', async ({ page }) => {
  const fake = await computer(page);
  await page.goto('/sessoes/7');
  const draft = page.getByRole('textbox', { name: 'Mensagem' });
  fake.talk.state = 'working';
  await fake.show();
  await draft.fill('Primeira');
  await page.getByRole('button', { name: 'Pôr na fila' }).click();
  await expect(draft).toHaveValue('');
  await draft.fill('Urgente');
  await page.getByRole('button', { name: 'Enviar agora' }).click();
  await expect(draft).toHaveValue('');
  expect(fake.sent.map((one) => one.body)).toEqual([
    { type: 'send', text: 'Primeira' },
    { type: 'send_now', text: 'Urgente' },
  ]);

  fake.failure = 'offline';
  await draft.fill('Não perca');
  await page.getByRole('button', { name: 'Enviar agora' }).click();
  await expect(page.getByText('Sem conexão com o computador')).toBeVisible();
  await expect(draft).toHaveValue('Não perca');
  await fake.drop();
  await expect(page.getByRole('button', { name: 'Enviar agora' })).toBeDisabled();
  expect(fake.sent).toHaveLength(2);
});

test('commands are chosen from the keyboard', async ({ page }) => {
  const fake = await computer(page);
  await page.goto('/sessoes/7');
  const draft = page.getByRole('textbox', { name: 'Mensagem' });
  await draft.fill('/plan');
  await draft.press('Enter');
  await expect.poll(() => fake.sent.at(-1)?.body).toEqual({ type: 'mode', mode: 'plan' });
  await draft.fill('/comp');
  await draft.press('Tab');
  await expect(draft).toHaveValue('/compact ');
});

test('a folder is only trusted when the operator says so', async ({ page }) => {
  const fake = await computer(page);
  await page.route('**/api/talks', async (route) => {
    const body = route.request().postDataJSON();
    fake.sent.push({ path: 'talks', body });
    await route.fulfill({
      json: body.trust === undefined ? { needs_trust: '/casa/loja' } : { id: 7 },
    });
  });
  await page.goto('/sessoes');
  await page.getByRole('button', { name: 'Nova sessão' }).click();
  await page.getByLabel('Quem responde').selectOption('OpenCode');
  await page.getByRole('button', { name: 'Iniciar sessão' }).click();
  await page.getByRole('button', { name: 'Abrir sem usar as configurações dela' }).click();
  await expect(page).toHaveURL('/sessoes/7');
  expect(fake.sent.at(-1)?.body).toMatchObject({ engine: 'opencode' });
  expect(fake.sent.map((one) => (one.body as { trust?: boolean }).trust)).toEqual([
    undefined,
    false,
  ]);
});

test('pairing takes the code out of the address', async ({ page }) => {
  const fake = await computer(page);
  await page.goto('/parear#segredo');
  await expect(page).toHaveURL('/parear');
  await page.getByLabel('Nome do aparelho').fill('Celular');
  await page.getByRole('button', { name: 'Parear' }).click();
  await expect(page).toHaveURL('/');
  expect(fake.sent[0]).toEqual({ path: 'pair', body: { code: 'segredo', name: 'Celular' } });
});

test('without the computer the last state stays, and a revoked device sees nothing', async ({
  page,
}) => {
  const fake = await computer(page);
  await page.goto('/cards');
  await expect(page.getByText('feat: entrega 1')).toBeVisible();
  fake.failure = 'offline';
  await expect(page.getByText('Você está vendo a última atualização')).toBeVisible();
  await expect(page.getByText('feat: entrega 1')).toBeVisible();
  fake.failure = { status: 401, body: { error: 'unpaired' } };
  await expect(page.getByRole('heading', { name: 'Parear este aparelho' })).toBeVisible();
  await expect(page.getByText('feat: entrega 1')).toBeHidden();
});

test('what is being filled in survives the refresh of the page', async ({ page }) => {
  await computer(page);
  await page.goto('/sessoes');
  await page.getByRole('button', { name: 'Nova sessão' }).click();
  await page.getByRole('combobox', { name: /^Projeto/ }).selectOption('');
  const folder = page.getByLabel('Pasta no computador');
  await folder.fill('/casa/outra');
  await page.waitForResponse('**/api/overview');
  await page.waitForResponse('**/api/overview');
  await expect(folder).toHaveValue('/casa/outra');
});

test('an agent is edited, and closing by accident keeps what was typed', async ({ page }) => {
  const fake = await computer(page);
  await page.goto('/agentes');
  await page.getByRole('article', { name: 'Dona Zuzu' }).click();
  await page.getByRole('button', { name: 'Editar agente' }).click();
  await expect(page.getByRole('button', { name: 'Salvar' })).toBeDisabled();
  const text = page.getByLabel('Instruções');
  await expect(text).toHaveValue('Faça bem.');
  await text.fill('Faça melhor.');
  await page.setViewportSize({ width: 667, height: 320 });
  await text.scrollIntoViewIfNeeded();
  await page.keyboard.press('Escape');
  await text.scrollIntoViewIfNeeded();
  await page.getByRole('button', { name: 'Fechar' }).click();
  const stay = page.getByRole('button', { name: 'Continuar editando' });
  await expect(stay).toBeInViewport({ ratio: 1 });
  await stay.click();
  await expect(text).toHaveValue('Faça melhor.');
  await page.getByRole('button', { name: 'Salvar' }).click();
  await expect(page.getByRole('dialog')).toBeHidden();
  expect(fake.sent).toEqual([
    {
      path: 'agents/dona-zuzu',
      body: {
        name: 'Dona Zuzu',
        stage: 'intake',
        model: '',
        when: null,
        instructions: 'Faça melhor.',
        seen: 'visto',
      },
    },
  ]);
});

test('a new reviewer needs a model from another family', async ({ page }) => {
  const fake = await computer(page);
  await page.goto('/agentes');
  await page.getByRole('button', { name: 'Novo agente' }).click();
  await page.getByLabel('Nome').fill('Vaga-lume');
  await page.getByLabel('Instruções').fill('Ilumine.');
  await page.getByLabel('Etapa').selectOption('review');
  await page.getByLabel('Modelo').fill('x/claude-y');
  const create = page.getByRole('button', { name: 'Criar agente' });
  await expect(create).toBeDisabled();
  await page.getByLabel('Modelo').fill('x/y');
  await page.getByLabel('Quando chamar').fill('mudou\na cor');
  await create.click();
  await expect(page.getByRole('dialog')).toBeHidden();
  expect(fake.sent[0]).toMatchObject({
    path: 'agents/vaga-lume',
    body: { when: 'mudou a cor', seen: null },
  });
});

test('a question about one card does not follow to another', async ({ page }) => {
  await computer(page);
  await page.goto('/cards/3');
  await page.getByRole('button', { name: 'Busca geral' }).click();
  await page.getByRole('searchbox').fill('entrega 2');
  await page.getByRole('button', { name: '#2' }).click();
  await page.getByRole('button', { name: 'Cancelar card' }).click();
  await expect(page.getByRole('dialog')).toBeVisible();
  await page.goBack();
  await expect(page.getByRole('heading', { name: 'feat: entrega 3' })).toBeVisible();
  await expect(page.getByRole('dialog')).toBeHidden();
});

test('on a phone the page itself scrolls, and its bars stay in place', async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 500 });
  await computer(page);
  await page.goto('/cards/3');
  await expect(page.getByRole('heading', { name: 'Etapas' })).toBeVisible();
  await page.evaluate(() => scrollTo(0, 200));
  expect(await page.evaluate(() => scrollY)).toBeGreaterThan(0);
  await expect(page.getByRole('button', { name: 'Busca geral' })).toBeInViewport({ ratio: 1 });
  const menu = page.getByRole('navigation', { name: 'Principal' });
  await expect(menu).toBeInViewport({ ratio: 1 });
  const bottom = await menu.evaluate((element) => element.getBoundingClientRect().bottom);
  expect(bottom).toBe(500);
  await menu.getByRole('link', { name: 'Cards' }).click();
  await expect.poll(() => page.evaluate(() => scrollY)).toBe(0);
});

test('the message field stays whole with the phone on its side and the keyboard open', async ({
  page,
}) => {
  await computer(page);
  await page.goto('/sessoes/7');
  const message = page.getByPlaceholder('Mensagem ou / para comandos');
  await message.click();
  await page.setViewportSize({ width: 844, height: 71 });
  const field = page.locator('.composer');
  await expect(field).toBeInViewport({ ratio: 1 });
  await page.mouse.move(300, 8);
  for (const distance of [-400, 400, 400]) {
    await page.mouse.wheel(0, distance);
    await page.waitForTimeout(100);
    await expect(field).toBeInViewport({ ratio: 1 });
  }
  await message.fill('Pode seguir');
  await expect(page.getByRole('button', { name: 'Enviar' })).toBeInViewport({ ratio: 1 });
});

test('a conversation follows the screen when the browser reports an inexact zoom', async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await computer(page);
  await page.goto('/sessoes');
  await page.locator('main a[href^="/sessoes/"]').first().click();
  const message = page.getByPlaceholder('Mensagem ou / para comandos');
  await expect(message).toBeInViewport({ ratio: 1 });
  await page.evaluate(() => {
    Object.defineProperty(VisualViewport.prototype, 'scale', { get: () => 1.0000001192 });
  });
  await page.setViewportSize({ width: 844, height: 390 });
  await expect(message).toBeInViewport({ ratio: 1 });
  await expect
    .poll(() => page.evaluate(() => document.body.getBoundingClientRect().bottom))
    .toBe(390);
});

test('the deliveries are told, and customers only hear about what is live', async ({ page }) => {
  const fake = await computer(page);
  await page.goto('/cards/1');
  await page.getByRole('button', { name: 'Está no ar' }).click();
  await expect.poll(() => fake.sent).toEqual([{ path: 'cards/1/live', body: { live: true } }]);

  await page.goto('/resumo');
  await page.getByRole('button', { name: 'Escrever texto' }).click();
  await page.getByLabel('Para quem').selectOption('customers');
  await page.getByLabel('Período').selectOption('Últimos 30 dias');
  await page.getByRole('button', { name: 'feat: entrega 1: está no ar' }).click();
  await page.getByRole('button', { name: 'Escrever', exact: true }).click();
  await expect(page.getByRole('dialog')).toBeHidden();
  expect(fake.sent.slice(1)).toEqual([
    { path: 'cards/1/live', body: { live: true } },
    { path: 'news', body: { audience: 'customers', days: 30, project: null } },
  ]);

  const id = Date.now();
  fake.overview.news = [
    { id, audience: 'team', project: null, days: 7, cards: [1], withheld: [2] },
  ];
  // As on the phone: no clipboard outside https.
  await page.addInitScript(() => Object.defineProperty(navigator, 'clipboard', { value: {} }));
  await page.reload();
  await page.getByRole('button', { name: 'Resumo para o time' }).click();
  await expect(page.getByText('Pix no carrinho')).toBeVisible();
  await expect(page.getByText('parecer ter uma credencial: #2')).toBeVisible();
  await page.getByRole('button', { name: 'Copiar texto' }).click();
  await expect(page.getByRole('button', { name: 'Copiado' })).toBeVisible();
});

test('an idea is researched first and then becomes cards', async ({ page }) => {
  const fake = await computer(page);
  await page.goto('/');
  await page.getByRole('button', { name: 'Novo pedido' }).click();
  await page.getByLabel('Por onde começar').selectOption('Pesquisar se vale a pena');
  await page.getByLabel('O que você precisa?').fill('Salvar o carrinho');
  await page.getByRole('button', { name: 'Pesquisar', exact: true }).click();
  await expect(page.getByRole('dialog')).toBeHidden();
  const project = '/casa/loja';
  expect(fake.sent).toEqual([
    { path: 'requests', body: { project, text: 'Salvar o carrinho', research: true } },
  ]);

  const asked = { id: 1, project, text: 'Salvar o carrinho', research: true, failed: false };
  fake.overview.requests = [{ ...asked, answer: '**Vale a pena**' }];
  await page.reload();
  await page.getByRole('button', { name: 'Transformar em cards' }).click();
  await expect.poll(() => fake.sent.length).toBe(2);
  const text = 'Salvar o carrinho\n\n# Pesquisa já feita\n\n**Vale a pena**';
  expect(fake.sent[1]).toEqual({ path: 'requests', body: { project, text } });
});

test('a check that only passed when repeated says so', async ({ page }) => {
  const fake = await computer(page);
  const kinds = [
    ['unstable', 'npm test'],
    ['lead', 'Muriçoca: go on'],
    ['unstable', 'cargo test'],
    ['check', 'npm test: exit 0'],
    ['check', 'cargo test: exit 0'],
  ];
  const events = kinds.map(([kind, detail]) => ({ card: 1, at_ms: 1, kind, detail }));
  fake.overview.cards = [card(1, 'verified', { events })];
  await page.goto('/cards/1');
  await page.getByRole('button', { name: 'Checagens' }).click();
  await expect(page.locator('.line', { hasText: 'cargo test' })).toContainText('Instável');
  await expect(page.locator('.line', { hasText: 'npm test' })).toContainText('Passou');
  await page.setViewportSize({ width: 667, height: 320 });
  await fits(page, 'checks');
});

test('a tracker issue becomes a card, and its comment leaves only after it is read', async ({
  page,
}) => {
  const fake = await computer(page);
  fake.overview.tracker = 'Tracker';
  await page.goto('/cards');
  await page.getByRole('button', { name: 'Novo pedido' }).click();
  await page.getByRole('button', { name: 'Trazer uma tarefa do Tracker' }).click();
  await page.getByLabel('Palavras do título').fill('carrinho');
  await page.getByRole('button', { name: 'Buscar', exact: true }).click();
  await expect(page.getByRole('button', { name: /LOJA-9.*Entregue/ })).toBeVisible();
  for (const [width, height] of [...SIZES.slice(1), SIZES[1]]) {
    await page.setViewportSize({ width, height });
    await expect(page.getByLabel('Palavras do título')).toHaveValue('carrinho');
    await fits(page, `tracker ${width}x${height}`);
  }
  await page.getByRole('button', { name: 'LOJA-12 · Salvar o carrinho' }).click();
  await expect(page).toHaveURL(/cards\/3$/);
  const project = '/casa/loja';
  expect(fake.sent).toEqual([{ path: 'tracker/cards', body: { from: 'p1', number: 12, project } }]);

  const comment = { text: 'Entregue: carrinho', sent_at_ms: null as number | null, unknown: false };
  const issue = { key: 'LOJA-12', tracker: 'Tracker', comment };
  fake.overview.cards = [card(1, 'delivered', { issue })];
  await page.goto('/cards/1');
  await page.getByLabel('Texto').fill('Entregue: o carrinho fica salvo');
  comment.unknown = true;
  fake.failure = { status: 422, body: { error: 'refused', message: 'Sem confirmação.' } };
  await page.getByRole('button', { name: 'Publicar comentário' }).click();
  await expect(page.getByText('Sem confirmação.')).toBeVisible();
  // The card could not be read again either, so the text is still here.
  await expect(page.getByLabel('Texto')).toHaveValue('Entregue: o carrinho fica salvo');
  fake.failure = null;
  fake.sent = [];
  comment.text = 'Entregue: o carrinho fica salvo';
  await page.reload();
  await expect(page.getByLabel('Texto')).not.toBeEditable();
  await page.getByRole('button', { name: 'Tentar de novo' }).click();
  await expect
    .poll(() => fake.sent)
    .toEqual([{ path: 'cards/1/comment', body: { text: 'Entregue: o carrinho fica salvo' } }]);
  comment.unknown = false;
  comment.sent_at_ms = Date.now();
  await page.reload();
  await expect(page.getByText('Publicado no Tracker')).toBeVisible();
});
