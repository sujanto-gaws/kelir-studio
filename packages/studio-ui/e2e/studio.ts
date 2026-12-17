import { execFileSync, spawn, type ChildProcess } from 'node:child_process'
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { createInterface } from 'node:readline'
import { fileURLToPath } from 'node:url'

import { test as base } from '@playwright/test'

const repo = fileURLToPath(new URL('../../../', import.meta.url))
export const KELIR = process.env.KELIR ?? join(repo, 'target/debug/kelir')

/** A copy of the sample app, committed to git. */
export class App {
  readonly root = mkdtempSync(join(tmpdir(), 'kelir-studio-e2e-'))
  url = ''
  private server?: ChildProcess

  constructor() {
    cpSync(join(repo, 'testdata/apps/procurement'), this.root, { recursive: true })
    this.git('init', '-q', '-b', 'work')
    this.git('add', '.')
    this.git('commit', '-qm', 'x')
  }

  git(...args: string[]): string {
    const who = ['-c', 'user.name=t', '-c', 'user.email=t@example.invalid']
    return execFileSync('git', [...who, ...args], { cwd: this.root, encoding: 'utf8' })
  }

  read = (path: string) => readFileSync(join(this.root, path), 'utf8')
  write = (path: string, text: string) => writeFileSync(join(this.root, path), text)
  edit = (path: string, from: string, to: string) => {
    const text = this.read(path)
    if (!text.includes(from)) throw new Error(`${path} has no ${from}`)
    this.write(path, text.replace(from, to))
  }

  async start(): Promise<void> {
    this.server = spawn(KELIR, ['studio', '--no-open', '--format', 'json'], { cwd: this.root })
    for await (const line of createInterface({ input: this.server.stdout! })) {
      this.url = JSON.parse(line).url
      return
    }
    throw new Error('kelir studio did not start')
  }

  async stop(): Promise<void> {
    if (!this.server || this.server.exitCode !== null || this.server.signalCode) return
    const ended = new Promise((done) => this.server!.once('exit', done))
    this.server.kill()
    await ended
  }

  async remove(): Promise<void> {
    await this.stop()
    rmSync(this.root, { recursive: true, force: true })
  }
}

export const test = base.extend<{ app: App }>({
  // eslint-disable-next-line no-empty-pattern -- Playwright asks for a pattern
  app: async ({}, use) => {
    const app = new App()
    await app.start()
    await use(app)
    await app.remove()
  },
})

export { expect } from '@playwright/test'
