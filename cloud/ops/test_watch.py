import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import call, patch

import watch


class WatchTests(unittest.TestCase):
    @patch('watch.publish', return_value=True)
    def test_debounce_repeat_and_recovery(self, publish):
        monitor = watch.Monitor()
        monitor.check(0, {'service'})
        monitor.check(15, set())
        monitor.check(30, {'queue'})
        publish.assert_not_called()
        monitor.check(45, {'queue'})
        monitor.check(60, {'metrics'})
        monitor.check(75, {'queue'})
        monitor.check(1845, {'queue'})
        monitor.check(1860, set())
        self.assertEqual(publish.call_args_list, [call('ALERT', {'queue'}),
                                                  call('ALERT', {'queue'}),
                                                  call('RECOVERED', {'queue'})])

    @patch('watch.publish', side_effect=[False, True])
    def test_hook_failure_retries(self, publish):
        monitor = watch.Monitor()
        for tick in (0, 15, 30, 45):
            monitor.check(tick, {'service'})
        self.assertEqual(publish.call_count, 2)

    @patch('watch.publish', return_value=True)
    def test_different_failure_does_not_report_recovery(self, publish):
        monitor = watch.Monitor()
        for tick, issue in enumerate(['backup', 'backup', 'service', 'service']):
            monitor.check(tick * 15, {issue})
        self.assertEqual(publish.call_args_list, [call('ALERT', {'backup'}), call('ALERT', {'service'})])

    @patch.dict(os.environ, {'TIMERBOX_METRICS_TOKEN': 'test'}, clear=True)
    def test_real_metric_format_and_backup_expiry(self):
        sample = ('timerbox_oldest_due_seconds 62\ntimerbox_start_delay_p95_seconds 1\n'
                  'timerbox_worker_up{worker="scheduler"} 0\ntimerbox_worker_up{worker="notify"} 1\n'
                  'timerbox_worker_up{worker="retention"} 1\n')
        with tempfile.TemporaryDirectory() as directory, patch('watch.LOCAL', Path(directory)):
            archive = Path(directory) / 'timerbox-20261215-030000.db.gz'
            archive.touch()
            with patch('watch.fetch', side_effect=['', sample]):
                self.assertEqual(watch.probe(), {'service', 'queue', 'scheduler'})
            os.utime(archive, (1, 1))
            with patch('watch.fetch', side_effect=['{"service":"timerbox-cloud"}', '']):
                self.assertEqual(watch.probe(), {'metrics', 'backup'})
