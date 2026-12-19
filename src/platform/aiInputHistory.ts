const MAX_ENTRIES = 50;

/** Session-only terminal-style input history for the AI chat composer. */
export class AiInputHistory {
  private entries: string[] = [];
  private cursor: number | null = null;
  private draft = '';

  submit(text: string): void {
    this.reset();
    if (text.trim().length === 0) {
      return;
    }
    if (this.entries[this.entries.length - 1] === text) {
      return;
    }
    this.entries.push(text);
    if (this.entries.length > MAX_ENTRIES) {
      this.entries.shift();
    }
  }

  move(direction: -1 | 1, draft: string): string | undefined {
    if (this.entries.length === 0) {
      return undefined;
    }

    if (direction === -1) {
      if (this.cursor === null) {
        this.draft = draft;
        this.cursor = this.entries.length - 1;
        return this.entries[this.cursor];
      }
      if (this.cursor === 0) {
        return undefined;
      }
      this.cursor -= 1;
      return this.entries[this.cursor];
    }

    if (this.cursor === null) {
      return undefined;
    }
    if (this.cursor < this.entries.length - 1) {
      this.cursor += 1;
      return this.entries[this.cursor];
    }

    const restored = this.draft;
    this.reset();
    return restored;
  }

  reset(): void {
    this.cursor = null;
    this.draft = '';
  }

  clear(): void {
    this.entries = [];
    this.reset();
  }
}
