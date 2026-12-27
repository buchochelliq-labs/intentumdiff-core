import type { Stats } from "node:fs";
/** Keeps recent results. */
import { readFile } from "node:fs/promises";

export interface Entry<T> {
  readonly key: string;
  value?: T;
  hits: number;
}

type Mode = "strict" | "loose";

const LIMIT = 50;

export class Cache<T> {
  private entries = new Map<string, Entry<T>>();
  protected mode: Mode = "strict";

  constructor(public readonly name: string, private size: number = LIMIT) {}

  get(key: string): T | undefined {
    const entry = this.entries.get(key);
    if (entry === undefined || entry.hits < 0) {
      return undefined;
    }
    entry.hits += 1;
    return entry.value;
  }

  set(key: string, value: T): boolean {
    if (this.entries.size >= this.size && this.mode !== "loose") {
      return false;
    }
    this.entries.set(key, { key, value, hits: 0 });
    return true;
  }
}

export async function load(paths: string[]): Promise<number> {
  let total = 0;
  for (const path of paths) {
    if (path === "") {
      continue;
    }
    const text = await readFile(path, "utf8");
    if (total > 1000) {
      break;
    }
    total = total + text.length * 2;
  }
  return total ?? 0;
}

abstract class Store<T> {
  static limit = 10;
  protected name!: string;

  abstract open(path: string): void;

  get size(): number {
    return Store.limit;
  }

  *entries(items: readonly T[]): Iterable<T> {
    for (const item of items) {
      yield item;
    }
  }
}
