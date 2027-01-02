import { execFileSync, spawn, type ChildProcess } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { expect, test as base } from '@playwright/test';

export const PORT = Number(process.env.E2E_PORT ?? 18610);
const PROGRAM = `${process.env.CARGO_TARGET_DIR ?? '../target'}/debug/mm-mixer`;

/// Its plug-in is not there, so the mixer plays and one strip is not as it should be.
const HALL = `
name = "Test"
rate = 48000
block = 256

[[strip]]
id = "voice"
name = "Voice"
kind = "input"
card = [1]
devices = [{ id = "eq", plugin = "missing", without_db = -20 }]

[[strip]]
id = "hall"
name = "Hall"
kind = "bus"
strips = ["voice@after-mute"]

[[output]]
name = "Hall"
card = [1, 2]
from = "hall@after-mute"
`;

/// A mixer of its own, with a clock in the place of the card.
export class Mixer {
  private process?: ChildProcess;
  private readonly folder = mkdtempSync(join(tmpdir(), 'master-mixer-'));

  constructor() {
    for (const folder of ['site', 'data']) mkdirSync(join(this.folder, folder));
    const strip = { trim_db: 0, pan: 0, fader_db: 0, muted: false, devices: {} };
    const eq = { on: true, values: { plugin: 'AAAA' } };
    const strips = { voice: { ...strip, devices: { eq } }, hall: strip };
    this.write('site/hall.toml', HALL);
    this.write('site/keys.json', JSON.stringify({ write: 'a-key-that-only-this-test-has' }));
    this.write(
      'site/computer.toml',
      `port = ${PORT}\ncard = { clock = { hears = 0.5 } }\n[plugins]\nmissing = '${join(this.folder, 'missing.vst3')}'\n`,
    );
    this.write('data/settings.json', JSON.stringify({ strips }));
    const written = new Date('2027-01-02T18:05:00Z');
    utimesSync(join(this.folder, 'data/settings.json'), written, written);
  }

  private write(name: string, text: string) {
    writeFileSync(join(this.folder, name), text);
  }

  async start() {
    const mixer = spawn(PROGRAM, ['--root', this.folder], { stdio: ['ignore', 'ignore', 'inherit'] });
    this.process = mixer;
    const answers = () => this.status().then(() => true, () => mixer.exitCode ?? false);
    await expect.poll(answers, { message: 'the mixer answers' }).toBe(true);
  }

  /// Ends it as the installer does.
  async stop() {
    const ended = new Promise((done) => this.process?.once('exit', done));
    await this.post('stop');
    await ended;
    this.process = undefined;
  }

  async post(what: 'on' | 'off' | 'stop') {
    const answer = await fetch(`http://127.0.0.1:${PORT}/api/${what}`, { method: 'POST' });
    expect(answer.ok, await answer.text()).toBe(true);
  }

  async status() {
    return (await fetch(`http://127.0.0.1:${PORT}/api/status`)).json();
  }

  /// As if it crashed.
  killSound() {
    const sound = execFileSync('pgrep', ['-P', String(this.process?.pid), '-f', ' sound'], { encoding: 'utf8' });
    for (const process of sound.trim().split('\n')) globalThis.process.kill(Number(process), 'SIGKILL');
  }

  /// For good, also when a test failed half-way.
  async end() {
    if (this.process) await this.stop().catch(() => this.process?.kill('SIGKILL'));
    rmSync(this.folder, { recursive: true, force: true });
  }
}

/// Every test has a mixer, and ends with a clean console; one that provokes a message says so.
export const test = base.extend<{ mixer: Mixer; allowed: RegExp[] }>({
  mixer: async ({}, use) => {
    const mixer = new Mixer();
    await mixer.start();
    await use(mixer);
    await mixer.end();
  },
  allowed: [
    async ({ page }, use) => {
      const allowed: RegExp[] = [];
      const said: string[] = [];
      page.on('pageerror', (error) => said.push(String(error)));
      page.on('console', (message) => {
        if (['error', 'warning'].includes(message.type())) said.push(message.text());
      });
      await use(allowed);
      expect(said.filter((text) => !allowed.some((one) => one.test(text)))).toEqual([]);
    },
    { auto: true },
  ],
});

export { expect };
