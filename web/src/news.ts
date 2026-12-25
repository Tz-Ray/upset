/** What the page tells about the lander that is hit, in words. */

import { TASKS, distance } from './names.ts';
import type { Craft, Outcome } from './pair.ts';

export interface End {
    readonly outcome: Outcome;
    readonly x: number;
}

const ENDS: Record<Outcome, string> = { flying: 'is still flying', landed: 'lands', crashed: 'crashes', lost: 'gets lost', panic: 'ends in a kernel that gives up' };

export interface Situation {
    readonly hit: End;
    /** Whether anything is different from the twin */
    readonly different: boolean;
    /** Flips so far, and how many come by themselves each second */
    readonly flips: number;
    readonly rate: number;
    /** How the one that is hit will end, and its twin, if somebody has flown ahead to see that */
    readonly known: End | undefined;
    readonly landing: End | undefined;
}

/** One sentence or two on how it ends. Never a promise while more flips are coming. */
export function foretell({ hit, different, flips, rate, known, landing }: Situation): string {
    const flying = hit.outcome === 'flying';
    if (!different) {
        if (flips === 0) return 'Both are the same, down to the last bit.';
        return `Both are the same again, down to the last bit${rate > 0 && flying ? ', until the next flip' : '. It lands like its twin'}.`;
    }
    if (rate > 0 && flying) return `${flips} ${flips === 1 ? 'bit' : 'bits'} flipped so far. How this ends depends on where the next ones hit.`;
    const end = flying ? known : hit;
    if (!end) return 'They are different. Flying ahead to see how it ends…';
    const apart = end.outcome === 'landed' && landing ? `, ${distance(end.x - landing.x)} from its twin` : '';
    return `${flying ? 'Seen ahead of time: it' : 'It'} ${ENDS[end.outcome]}${apart}.`;
}

/** What the list says already. All times are in nanoseconds. */
export interface Listed {
    readonly ended: boolean;
    /** How often each task failed, and how often it got stuck */
    readonly counts: readonly number[];
    /** When each of these grew last */
    readonly grew: readonly number[];
}

export const listed = (hit: Craft): Listed => ({ ended: hit.outcome !== 'flying', counts: [...hit.faults, ...hit.stuck], grew: [] });

/** After a flip that is in the list, what it does belongs there too, also if it is the same as before. */
export const afterFlip = (before: Listed): Listed => ({ ...before, grew: [] });

/** A count that goes on and on is told once, and again when it stood still for so long. */
const STILL = 1e9;

/**
 * What is new since `before`. The counts are those of the supervisor, which is itself in the memory that is hit, so these are its
 * words and not facts.
 */
export function news(before: Listed, hit: Craft, now: number): { listed: Listed; lines: { time: number; what: string }[] } {
    const { ended, counts } = listed(hit);
    // The clock of the craft stops when it is down, while the twin flies on.
    const time = ended ? Math.min(now, hit.milliseconds * 1e6) : now;
    const lines: { time: number; what: string }[] = [], grew = counts.map((_, i) => before.grew[i] ?? -Infinity);
    for (const [i, count] of counts.entries()) {
        if (count <= (before.counts[i] ?? 0)) continue;
        if (time - (grew[i] ?? 0) > STILL) lines.push({ time, what: `The supervisor says that ${TASKS[i % 7]} ${i < 7 ? 'reached where it may not' : 'got stuck'}.` });
        grew[i] = time;
    }
    if (ended && !before.ended) {
        const how = `${Math.hypot(hit.vx, hit.vy).toFixed(1)} m/s`;
        lines.push({ time, what: hit.outcome === 'landed' ? `Landed at ${how}.` : hit.outcome === 'crashed' ? `Crashed at ${how}.` : `It ${ENDS[hit.outcome]}.` });
    }
    return { listed: { ended, counts, grew }, lines };
}
