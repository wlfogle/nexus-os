import { describe, expect, it } from 'vitest';
import { predictFromHistory } from './historyPrediction';

describe('local history completion', () => {
  it('returns a matching extension without any backend dependency', () => {
    expect(predictFromHistory('git s', ['git status', 'ls'])).toBe('git status');
  });
  it('prefers frequency, then the newest matching entry', () => {
    expect(predictFromHistory('git ', ['git show', 'git status', 'git status'])).toBe('git status');
    expect(predictFromHistory('git ', ['git show', 'git status'])).toBe('git show');
  });
  it('does not generate unsolicited predictions or rewrite complete commands', () => {
    expect(predictFromHistory('', ['git status'])).toBe('');
    expect(predictFromHistory('git status', ['git status'])).toBe('');
    expect(predictFromHistory('cargo', ['git status'])).toBe('');
    expect(predictFromHistory('* explain', ['* explain this'])).toBe('');
  });
});
