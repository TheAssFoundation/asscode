# SPDX-License-Identifier: GPL-3.0-or-later
import json
import unittest
from unittest.mock import patch
from test_read_limits import helper


class Usage(unittest.TestCase):
    def setUp(self):
        self.session = dict(kind='session', group='session', percent=0, resets_at=None, is_active=False)
        self.week = dict(kind='weekly_all', group='weekly', percent=66, resets_at='2030-01-01T00:00:00Z')
        self.model = dict(self.week, kind='weekly_scoped', scope={'model': {'display_name': 'Fable'}})
        self.rates = dict(limits=[self.session, self.week, self.model], extra_usage={'is_enabled': False})
        self.result = dict(type='result', subtype='success', num_turns=0, total_cost_usd=0)

    def stream(self):
        return json.dumps(dict(type='assistant', usage_report={'rate_limits': self.rates})) + '\n' + json.dumps(self.result)

    def parse(self):
        return helper.ClaudeLimits.parse(self.stream(), 100)

    def test_windows(self):
        general, model = self.parse()
        self.assertEqual([w['remaining'] for w in general['windows']], [100, 34])
        self.assertIs(general['credits_enabled'], False)
        self.assertEqual(model['key'], 'claude_fable')
        self.assertEqual(model['windows'][0]['remaining'], 34)

    def test_billing_requires_explicit_boolean(self):
        for value in (None, {}, {'is_enabled': 'false'}, {'is_enabled': 0}):
            self.rates['extra_usage'] = value
            self.assertNotIn('credits_enabled', self.parse()[0])
        self.rates['extra_usage'] = {'is_enabled': True}
        self.assertIs(self.parse()[0]['credits_enabled'], True)

    def test_scoped_absent(self):
        self.rates['limits'].pop()
        self.assertTrue(self.parse()[1]['error'])

    def test_bad_windows(self):
        for rows in ([self.week], [self.session, self.week, self.week],
                     [self.session, dict(self.week, resets_at='1970-01-01T00:00:01Z')],
                     [self.session, dict(self.week, percent=True)], [self.session, dict(self.week, percent=-1)]):
            self.rates['limits'] = rows
            with self.assertRaises(ValueError):
                self.parse()

    def test_unused_window_marked_active(self):
        """Right after the weekly reset, before anything is sent: nothing used, no 5-hour window open yet, and the
        session limit is the one marked active. Refusing this kept AssCode from ever opening a window."""
        self.week['percent'] = self.model['percent'] = 0
        self.session['is_active'] = True
        general = self.parse()[0]
        self.assertEqual([w['remaining'] for w in general['windows']], [100, 100])
        self.assertIsNone(general['windows'][0]['resets_at'])
        self.session['percent'] = 1
        with self.assertRaisesRegex(helper.InvalidLimit, 'missing reset'):
            self.parse()

    @patch.object(helper.subprocess, 'run')
    def test_failure_names_the_rule_but_never_the_output(self, run):
        meter = helper.ClaudeLimits()
        meter.binary = '/usr/bin/claude'
        self.session['percent'] = 1
        for stream, why in ((self.stream(), 'missing reset'), ('private detail', 'JSONDecodeError')):
            run.side_effect = [helper.subprocess.CompletedProcess([], 0, stdout=x) for x in
                               ('2.1.352 (Claude Code)', '{"loggedIn":true,"authMethod":"claude.ai"}', stream)]
            meter._query()
            self.assertEqual(meter.snapshot, ([], 'Claude Code /usage unavailable (%s)' % why))

    def test_no_turns_or_cost(self):
        for key in ('num_turns', 'total_cost_usd'):
            self.result[key] = 1
            with self.assertRaises(ValueError):
                self.parse()
            self.result[key] = 0

    @patch.object(helper.subprocess, 'run')
    def test_live_and_failed_refresh(self, run):
        meter = helper.ClaudeLimits()
        meter.binary = '/usr/bin/claude'
        output = ['2.1.352 (Claude Code)', '{"loggedIn":true,"authMethod":"claude.ai"}', self.stream()]
        run.side_effect = [helper.subprocess.CompletedProcess([], 0, stdout=x) for x in output]
        meter._query()
        self.assertEqual(run.call_args.args[0][1:3], ['-p', '/usage'])
        self.assertEqual(run.call_args.kwargs['cwd'], '/')
        now = helper.time.time()
        self.assertTrue(meter.entries(now)[0])
        self.assertFalse(meter.entries(now + 901)[0])
        run.side_effect = OSError('private detail')
        meter._query()
        self.assertFalse(meter.entries(now)[0])
        self.assertNotIn('private detail', meter.snapshot[1])
        # A failed query (for example at a window rollover) is retried within a minute, not five.
        self.assertLessEqual(meter.next - helper.time.monotonic(), helper.ClaudeLimits.RETRY)

    def test_opt_out(self):
        self.assertIsNone(helper.Ai(['claude'], 5, False).claude)
        self.assertIsNone(helper.Ai(['codex'], 5, True).claude)

    @patch.object(helper.subprocess, 'run')
    def test_no_query_with_old_cli_or_non_plan_login(self, run):
        meter = helper.ClaudeLimits()
        meter.binary = '/usr/bin/claude'
        for outputs in (['2.1.351'], ['2.1.352', '{"loggedIn":true,"authMethod":"console"}']):
            run.reset_mock()
            run.side_effect = [helper.subprocess.CompletedProcess([], 0, stdout=x) for x in outputs]
            meter._query()
            self.assertEqual(run.call_count, len(outputs))
            self.assertFalse(meter.snapshot[0])

    @patch.object(helper, 'read_limits')
    def test_fallback_cannot_authorize_after_failure(self, read):
        ai = helper.Ai(['claude'], 5, True)
        ai.claude.binary = None
        read.side_effect = lambda now: {'tools': [{'key': 'claude', 'windows': [{'remaining': 90}]}]}
        ai.claude.snapshot = self.parse(), None
        self.assertIs(ai._limits(101)['tools'][0]['credits_enabled'], False)
        ai.claude.snapshot = [], 'unavailable'
        fallback, = ai._limits(102)['tools']
        self.assertNotIn('credits_enabled', fallback)
        self.assertEqual(fallback['error'], 'unavailable')
