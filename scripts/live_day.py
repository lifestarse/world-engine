#!/usr/bin/env python3
"""Does a person live in this world? One new world, two looks:
 1. A resident is driven for DAYS days through the door a player uses, by common sense: he drinks, eats, sleeps, works. His
    answers are held against what changed in the world.
 2. Then the residents live DAYS days by themselves, every day in detail, and are weighed before and after.
What is a fault:
  offered-refused   the menu offers a row and the act refuses it
  done-nothing      the answer is "done", and neither he, his things, his place nor any event changed
  refused-changed   the answer is a refusal, and yet he has other things, food, coins or another place
  no-way            a need stands at "severe" for three hours, and no row of the menu does anything about it
  clock, slow       the minute jumps back; a step takes over 20 s
  dead, wasted      a resident died of hunger or thirst, lost over a fiftieth of his weight per day lived, or is short of
                    more than a day's food or of a thirtieth of his weight in water
Usage: live_day.py PROGRAM DIR(new) SEED [DAYS=2]      Exit 0: he lives; 1: faults; 2: no world."""
import collections
import json
import os
import subprocess
import sys
import time

PROG, DIR, SEED = sys.argv[1:4]
DAYS = int(sys.argv[4]) if len(sys.argv) > 4 else 2
CAP = ['systemd-run', '--scope', '-q', '-p', 'MemoryMax=4G', '-p', 'MemorySwapMax=0'] if os.geteuid() == 0 else []
RANK = {'none': 0, 'mild': 1, 'strong': 2, 'severe': 3}
MEETS = {'hunger': {'eat', 'cook', 'buy', 'go', 'ask', 'take', 'pick_up'}, 'thirst': {'drink', 'go'}, 'sleep': {'sleep'}, 'fatigue': {'rest', 'sleep'}}


class Engine:
    def __init__(self):
        self.p = subprocess.Popen(CAP + [PROG, 'serve', '--god', '--dry-run', DIR], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

    def __call__(self, op, **k):
        self.p.stdin.write(json.dumps({'op': op, **k}) + '\n')
        self.p.stdin.flush()
        while True:
            line = self.p.stdout.readline()
            if not line:
                raise RuntimeError('the engine died at ' + op)
            r = json.loads(line)
            if 'event' not in r:
                return r


def folk_of(e):
    return e('inspect', select='people')['result']['people']


def person(e, who):
    r = e('inspect', select='person', person=who)['result']
    return r, (r['state'].get('body') or {}).get('needs')


def facts(e, who, o):
    """What he has and is, without what time alone moves on."""
    r, n = person(e, who)
    food = collections.Counter()
    for x in r['larder']:
        food[x['spec']] += x['grams']
    return {'place': r['place'], 'coins': o['me']['coins'], 'held': sorted((h['slot'], h['what']) for h in o['me']['held']), 'food': dict(food),
            'gut': (round(n['reserves']['gut_kcal']), round(n['reserves']['gut_ml'])), 'asleep': n['sleep']['asleep'],
            'here': sorted((x.get('what') or '') for x in o['seen'] if x['kind'] == 'thing')}


def choose(o, t, mem):
    """The row a sensible person takes, or None to wait half an hour."""
    need = {k: RANK.get(v, 0) for k, v in o['me']['needs'].items()}
    rows = collections.defaultdict(list)
    for m in o['menu']:
        rows[m['verb']].append(m)
    leads = {(x['exit'] or {}).get('place'): x.get('to') for x in o['place'].get('exits', [])}
    kind, night = o['place']['kind'], o['time'].get('part') == 'night'

    def go(*to):
        return next((m for m in rows['go'] if leads.get((m.get('target') or {}).get('place')) in to), None)
    if kind in ('shop', 'market'):
        mem['shop'] = t
    if need['thirst'] >= 1 and rows['drink']:
        return rows['drink'][0]
    if need['hunger'] >= 1:
        for v in ('eat', 'cook'):
            if rows[v]:
                return rows[v][0]
        if rows['buy'] and t - mem.get('bought', -9999) > 240:
            mem['bought'] = t
            return rows['buy'][0]
        if not night and t - mem.get('shop', -9999) > 240 and (go('shop', 'market') or go('street')):
            return go('shop', 'market') or go('street')
    if rows['sleep'] and (night or need['sleep'] >= 2) and t - mem.get('slept', -9999) > 600:
        mem['slept'] = t
        return rows['sleep'][0]
    if rows['work'] and need['fatigue'] < 3 and not night:
        return rows['work'][0]
    if need['fatigue'] >= 2 and rows['rest']:
        return rows['rest'][0]
    # Once each: washing, talking, looking at things and whatever else is offered here, but no journeys.
    if not night:
        for v in sorted(rows):
            if v not in ('go', 'travel', 'sleep', 'work', 'eat', 'cook', 'buy', 'wait') and v not in mem.setdefault('tried', set()):
                mem['tried'].add(v)
                return rows[v][0]
    if kind not in ('room', 'home'):
        return go('room', 'home', 'house', 'dwelling') or go('street')
    return None


def through_the_door(bad):
    e = Engine()
    able = [p for p in folk_of(e) if p['alive'] and p['age_band'] == 'adult']
    me = min(able, key=lambda p: (p['occupation'] is None, p['site'], p['person']))
    who = me['person']
    print('driven:', me['name'], me['age_years'], me['occupation'])
    c = e('attach', person=who)['controller']
    start = last = e('info')['now']['minute']
    seq, before, mem, severe, tally = 0, None, {}, {}, collections.Counter()
    while True:
        clock = time.time()
        r = e('step', budget_ms=3600000)
        if time.time() - clock > 20:
            bad.append(('slow', 'a step of %.0f s' % (time.time() - clock)))
        if c not in [(w['controller'] if isinstance(w, dict) else w) for w in r.get('waiting', [])]:
            if r.get('waiting') or not r.get('done'):
                continue
            bad.append(('dead', 'the driven one is no more'))
            break
        o, now = e('observe', controller=c)['observation'], e('info')['now']['minute']
        if now < last:
            bad.append(('clock', 'back by %d min' % (last - now)))
        t, last, f = now - start, now, facts(e, who, o)
        events = e('events', limit=100000, since=seq)['events']
        seq = max([seq] + [x['seq'] for x in events])
        verbs = {m['verb'] for m in o['menu']}
        for need, ways in MEETS.items():
            if RANK.get(o['me']['needs'].get(need), 0) < 3 or verbs & ways:
                severe.pop(need, None)
            elif t - severe.setdefault(need, t) >= 180:
                bad.append(('no-way', need, 'rows: ' + ' '.join(sorted(verbs))[:120]))
                severe[need] = t
        if before:
            old, act = before
            diff = {k: (old[k], f[k]) for k in f if old[k] != f[k]}
            told = [x for x in events if x['kind'] != 'core.gap' and str(int(who[2:], 16)) in json.dumps(x)]
            for z in o['results']:
                tally[z['feel']] += 1
                tag = None
                if z['feel'] == 'refused' and act:
                    tag = 'offered-refused'
                elif z['feel'] == 'refused' and set(diff) & {'place', 'coins', 'food', 'held'}:
                    tag = 'refused-changed'
                elif z['feel'] == 'done' and not diff and not told:
                    tag = 'done-nothing'
                if tag:
                    bad.append((tag, act or 'wait', str(z.get('refusal', ''))[:120]))
                if z['feel'] == 'refused' and act:
                    mem.setdefault('no', {})[act] = t
                print('%5d %-10s %-8s %s %s' % (t, act or 'wait', z['feel'], json.dumps(diff, ensure_ascii=False)[:300], '<== %s %s' % (tag, z.get('refusal', '')) if tag else ''), flush=True)
        if t >= DAYS * 1440:
            break
        m = choose(o, t, mem)
        q = e('submit', controller=c, intent={'choice': {'move': m['id']}} if m else {'choice': 'wait'})
        if not q.get('ok'):
            bad.append(('offered-refused', m and m['verb'], json.dumps(q.get('error'))[:120]))
            e('submit', controller=c, intent={'choice': 'wait'})
        before = (f, m and m['verb'])
    print('driven for %d min; answers %s' % (last - start, dict(tally)))
    e('close')


def by_themselves(bad):
    def look():
        e = Engine()
        out = {p['person']: (p, person(e, p['person'])[1]) for p in folk_of(e)}
        events = e('events', limit=1000000, since=0)['events']
        e('close')
        return out, events
    was, _ = look()
    clock = time.time()
    r = subprocess.run(CAP + [PROG, 'run', DIR, '--days', str(DAYS), '--live', '--quiet'], capture_output=True, text=True)
    if r.returncode:
        bad.append(('dead', 'the run ended with %d' % r.returncode, r.stderr[-200:]))
        return
    now, events = look()
    print('%d days by themselves in %.0f s' % (DAYS, time.time() - clock))
    for x in events:
        body = x.get('body')
        what = next(iter(body), '') if isinstance(body, dict) else ''
        text = json.dumps(body)
        if 'died' in what and ('starvation' in text or 'thirst' in text):
            bad.append(('dead', text[:160]))
    for k, (p, n) in was.items():
        after = now.get(k, (None, None))[1]
        if not (n and after and p['alive'] and now[k][0]['alive']):
            continue
        a, b = n['reserves'], after['reserves']
        lost, owed = 1 - b['kg'] / a['kg'], -min(0, b['store_kcal'] + b['gut_kcal'])
        print('  %-24s %5.1f kg %.1f -> %.1f, owed %d kcal, %d ml' % (p['name'][:24], p['age_years'], a['kg'], b['kg'], owed, b['water_def_ml']))
        if lost > 0.02 * DAYS:
            bad.append(('wasted', p['name'], '%.1f%% of the weight' % (100 * lost)))
        # Kleiber's law: a day of rest takes 70 kcal per kg to the power 3/4.
        elif owed > 70 * b['kg'] ** 0.75 or b['water_def_ml'] > 1000 * b['kg'] / 30:
            bad.append(('wasted', p['name'], 'owed %d kcal and %d ml' % (owed, b['water_def_ml'])))


def main():
    r = subprocess.run(CAP + [PROG, 'new', DIR, '--seed', SEED], capture_output=True, text=True)
    try:
        ok = json.loads(r.stdout.split('\n')[0]).get('ok')
    except ValueError:
        ok = False
    if not ok:
        print('no world:', (r.stdout + r.stderr)[:400])
        return 2
    bad = []
    through_the_door(bad)
    by_themselves(bad)
    for k, n in collections.Counter(' | '.join(map(str, b)) for b in bad).most_common():
        print('FAULT %d x %s' % (n, k))
    print('seed %s: %d faults' % (SEED, len(bad)))
    return 1 if bad else 0


sys.exit(main())
