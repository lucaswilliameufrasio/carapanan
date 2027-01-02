/** Draw an agent in pixels: a portrait, or the agent in its landscape. */
export function draw(canvas: HTMLCanvasElement, figure: number, portrait: boolean, dark: boolean) {
  const c = canvas.getContext('2d');
  if (!c) {
    return;
  }
  const i = figure % 6;
  canvas.width = portrait ? 48 : 192;
  canvas.height = portrait ? 48 : 54;
  const rect = (x: number, y: number, w: number, h: number, f: string | CanvasGradient) => {
    c.fillStyle = f;
    c.fillRect(Math.floor(x), Math.floor(y), w, h);
  };
  let seed = 79 + i * 1024;
  const rand = (n: number) => {
    seed = (seed * 16807) % 2147483647;
    return Math.floor((seed / 2147483647) * n);
  };
  let [sky, light, far, mid, near, grass, shade, base, hi] = [
    'c0afff f9e3ff c4a9ef 9985d9 6956ac a98bee 7852d9 ac87ff e6d6ff',
    '96e1d8 eaffdc 9adbc3 58b49d 288277 7bdfa1 219575 56dda5 c2ffde',
    'ffbb91 ffe8bd ffb283 e78a64 b35d4b ffad62 d95927 ff8844 ffdaa1',
    '95c6ff e0f6ff 9dbfea 759ce0 4664ab 70b7ff 3068cf 529dff b9e9ff',
    'ffbedd fff0ed f3b2ce db80aa a75483 ffa5c4 d74983 ff80b1 ffd6e6',
    'ffdb84 fff5cf f5ce7e e4ac53 a5713b ffce58 de8924 ffc138 fff2ab',
  ][i]
    .split(' ')
    .map((s) => `#${s}`);
  if (!portrait) {
    if (dark) {
      [sky, light, far, mid, near, grass] = [
        '282052 aa92ed 7462bc 574592 372e64 9475d9',
        '0d3447 78cdbf 317d80 235e68 123e4b 49b39d',
        '502346 ff9e74 be6666 90415d 572945 e58164',
        '16264c 77a7ff 476cb8 344f92 1e3261 6899f5',
        '462147 ffa9da ab5897 833e79 572b58 f487c1',
        '402b44 ffcc7a b47a50 885640 503244 f9ab58',
      ][i]
        .split(' ')
        .map((s) => `#${s}`);
    }
    const gradient = c.createLinearGradient(0, 0, 0, 45);
    gradient.addColorStop(0, sky);
    gradient.addColorStop(1, light);
    rect(0, 0, 192, 54, gradient);
    const disk = (x: number, y: number, r: number, f: string) => {
      for (let j = -r; j <= r; j++) {
        const l = Math.round(Math.sqrt(r * r - j * j));
        rect(x - l, y + j, 2 * l + 1, 1, f);
      }
    };
    disk([146, 45, 138, 48, 143, 139][i], 19, 9, '#fffbe2');
    for (let n = 0; n < 9; n++) {
      const x = rand(210) - 15,
        y = 5 + rand(23);
      c.globalAlpha = dark ? 0.15 : 0.56;
      for (let t = 0; t < 5; t++)
        rect(x + rand(16), y - rand(3), 4 + rand(11), 1 + rand(3), 'white');
      rect(x - 4, y + 2, 22, 1, 'white');
      c.globalAlpha = 1;
    }
    if (dark)
      for (let j = 1; j < 44; j++) rect((j * 71) % 192, (j * j * 13) % 31, 1, 1, '#ffffffaa');
    for (let n = 0; n < 15; n++) {
      const x = rand(192),
        y = rand(30);
      rect(x, y, 1, 1, 'white');
      if (n % 4 === 0) {
        rect(x - 1, y, 3, 1, 'white');
        rect(x, y - 1, 1, 3, 'white');
      }
    }
    for (let layer = 0; layer < 3; layer++) {
      const color = [far, mid, near][layer],
        y = 34 + layer * 7;
      for (let x = 0; x < 192; x++) {
        const wave = Math.sin(x * 0.072 + layer * 3 + i) + 0.6 * Math.cos(x * 0.14 + i + layer);
        let h = y + Math.floor(wave * (5 - layer) + rand(2));
        if (i === 0 && layer === 0)
          h = 19 + Math.floor(Math.abs(((x + 12) % 63) - 31) * 0.77) + rand(2);
        rect(x, h, 1, 54, color);
        if (i === 0 && !layer && h < 26 + rand(4)) rect(x, h, 1, 28 - h + rand(3), '#fff4ff');
        if (i === 3 && x % 9 === 0) {
          const j = y - rand(15);
          rect(x, j, 8, 40, color);
          rect(x + 2, j - 2, 4, 2, color);
          rect(x + 3, j - 6, 1, 5, color);
          for (let k = 0; k < 9; k++)
            if (rand(2)) rect(x + 1 + (k % 3) * 2, j + 2 + Math.floor(k / 3) * 3, 1, 2, light);
        }
        if (i === 2 && !layer && x % 41 === 0) {
          rect(x, h - 11, 14, 24, color);
          rect(x - 2, h - 6, 19, 13, color);
        }
        if ((i === 0 || i === 1) && layer && rand(5) === 0) {
          const s = 3 + rand(i ? 12 : 7);
          for (let k = 0; k < s; k++) {
            const w = Math.floor(k * 0.32);
            rect(x - w, h - s + k, 2 * w + 1, 2, color);
          }
        }
      }
    }
    for (const x of [14, 33, 155, 177]) {
      const h = 9 + rand(11);
      if (i === 2) {
        rect(x, 50 - h, 3, h, near);
        rect(x - 4, 54 - h, 2, 6, near);
        rect(x - 4, 58 - h, 5, 2, near);
        rect(x + 4, 51 - h, 2, 6, near);
        rect(x + 2, 55 - h, 4, 2, near);
      }
      if (i === 4 || i === 1) {
        rect(x, 49 - h, 3, h, near);
        for (let j = 0; j < 18; j++) {
          const a = x + rand(18) - 9,
            b = 50 - h + rand(9) - 6;
          disk(a, b, 3 + rand(4), j < 9 ? mid : far);
          rect(a, b - 2, 3, 1, light);
        }
      }
      if (i === 5 && (x === 33 || x === 155)) {
        rect(x - 2, 31, 5, 17, '#fff5da');
        rect(x + 2, 31, 2, 17, mid);
        for (let j = -8; j < 9; j++) {
          rect(x + j, 31 + j, 2, 2, near);
          rect(x - j, 31 + j, 2, 2, near);
        }
      }
    }
    for (let x = 0; x < 192; x++) {
      const y = 49 + rand(2) - Math.floor(Math.abs(x - 96) / 31);
      rect(x, y, 1, 9, near);
      rect(x, y - rand(3), 1, 3, grass);
      if (rand(9) === 0) rect(x, y - rand(5), 2, 1, light);
    }
    rect(78, 48, 36, 2, '#24213766');
  }
  c.save();
  c.translate(portrait ? 2 : 74, portrait ? 2 : 5);
  c.scale(2, 2);
  const black = '#231e30',
    white = '#fffdf6';
  const box = (x: number, y: number, w: number, h: number, f = base) => {
    rect(x + 1, y, w - 2, h, black);
    rect(x, y + 1, w, h - 2, black);
    rect(x + 1, y + 1, w - 2, h - 2, f);
  };
  // Boots, chassis and articulated arms
  for (const x of [5, 12]) {
    box(x, 18, 5, 4, shade);
    rect(x + 1, 19, 2, 1, base);
  }
  box(5, 12, 12, 8, shade);
  rect(7, 15, 8, 3, base);
  rect(9, 16, 4, 2, black);
  rect(10, 16, 2, 1, hi);
  for (const x of [2, 16]) {
    box(x, 14, 4, 5, shade);
    rect(x + 1, 15, 2, 2, base);
  }
  if (i === 0 || i === 3) {
    rect(10, 2, 1, 5, black);
    box(9, 0, 3, 3, i ? '#ff775c' : base);
  }
  if (i === 1) {
    rect(10, 2, 2, 4, black);
    box(5, 0, 6, 4, base);
    box(11, 1, 6, 4, shade);
  }
  if (i === 2 || i === 4)
    for (const x of [3, 15]) {
      box(x, 1, 4, 8, i === 4 ? hi : base);
      rect(x + 1, 3, 2, 3, shade);
    }
  if (i === 5) {
    box(7, 2, 8, 4, shade);
    rect(10, 0, 2, 4, black);
  }
  for (const x of [0, 18]) box(x, 8, 4, 6, shade);
  box(2, 4, 18, 12, shade);
  rect(3, 6, 16, 7, base);
  rect(4, 5, 14, 2, base);
  rect(5, 5, 9, 1, hi);
  rect(4, 6, 2, 1, hi);
  box(4, 7, 14, 7, black);
  for (const x of [7, 13]) {
    rect(x, 9, 2, 3, i === 3 ? '#8ceaff' : white);
    if (i === 4) {
      rect(x - 1, 10, 4, 2, black);
      rect(x - 1, 10, 1, 1, white);
      rect(x + 2, 10, 1, 1, white);
    }
    rect(x - 1, 12, 2, 1, i === 2 ? '#ff8554' : shade);
  }
  if (i === 5) {
    rect(2, 7, 18, 1, black);
    rect(1, 6, 20, 1, base);
    rect(10, 4, 2, 2, hi);
  }
  if (i === 3) {
    rect(1, 6, 1, 5, black);
    rect(20, 6, 1, 5, black);
  }
  c.restore();
}
