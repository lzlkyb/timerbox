import { useEffect, useState } from 'react';
import { CalendarDays, Clock3, Shuffle, Footprints, CalendarClock, Repeat2 } from 'lucide-react';
import type { Schedule } from '../../src/api';
import { previewSchedule } from '../../src/timeEditor';
import { planToday, formatRange, type StepSettings } from '../../src/zeppPlan';
import { weekdayText } from '../../src/WeekdayPicker';

// 时针、分针对应下一次计划时间。插画不表示已经执行。
function Dial({ time }: { time: string }) {
  const [h, m] = time.split(':').map(Number);
  return (
    <svg className="dial" aria-hidden="true" viewBox="0 0 130 130">
      <circle cx="65" cy="65" r="62" fill="none" stroke="#c59039" strokeOpacity=".28" strokeDasharray="1 5" />
      <circle cx="65" cy="65" r="54" fill="#ffcd77" />
      <circle cx="65" cy="65" r="48" fill="#fffbf2" />
      {Array.from({ length: 60 }, (_, i) => (
        <path
          key={i}
          transform={'rotate(' + i * 6 + ' 65 65)'}
          d={i % 5 ? 'M65 22v2' : 'M65 22v5'}
          stroke={i % 5 ? '#d3be98' : '#835723'}
          strokeWidth={i % 5 ? 1 : 2}
          strokeLinecap="round"
        />
      ))}
      <path
        d="M65 65V41"
        transform={'rotate(' + (h * 30 + m * 0.5) + ' 65 65)'}
        stroke="#422f1e"
        strokeWidth="5"
        strokeLinecap="round"
      />
      <path
        d="M65 65V31"
        transform={'rotate(' + m * 6 + ' 65 65)'}
        stroke="#422f1e"
        strokeWidth="3.5"
        strokeLinecap="round"
      />
      <circle cx="65" cy="65" r="4" fill="#e68e21" />
    </svg>
  );
}

export default function Preview({
  schedule,
  step,
  detail,
  count,
  error,
}: {
  schedule: Schedule;
  step?: StepSettings;
  detail: string;
  count: number;
  error?: string;
}) {
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const id = setTimeout(() => setNow(new Date()), 60000 - (now.getTime() % 60000));
    return () => clearTimeout(id);
  }, [now]);
  const next = previewSchedule(schedule, now);
  const slot = step && !error && planToday({ settings: step, schedule, now }).slots[0];
  return (
    <aside className="forecast" aria-label="执行预览" aria-live="polite">
      <div className="forecast-top">
        <div>
          <CalendarClock size={16} />
          下次计划
        </div>
        <strong>{next?.time ?? '--:--'}</strong>
        <small>{next?.day ?? '请设置执行时间'}</small>
        {next && <Dial time={next.time} />}
      </div>
      <dl>
        <div>
          <dt>
            <Repeat2 />
            重复周期
          </dt>
          <dd>{weekdayText(schedule.weekdays)}</dd>
        </div>
        <div>
          <dt>
            <Clock3 />
            执行频次
          </dt>
          <dd>{schedule.times.length} 次 / 天</dd>
        </div>
        <div>
          <dt>
            <Shuffle />
            随机延迟
          </dt>
          <dd>{next?.delay ? '0–' + next.delay + ' 分钟' : next ? '准点' : '—'}</dd>
        </div>
      </dl>
      <div className="estimate">
        {step ? (
          <>
            <span>
              <Footprints size={16} />
              {count > 1 ? '首个账号预计步数' : '下次预计步数'}
            </span>
            <strong>{slot ? slot.skip || formatRange(slot.lo, slot.hi, slot.exact) : '—'}</strong>
            <small>{error || (slot && slot.note) || detail}</small>
          </>
        ) : (
          <>
            <span>
              <CalendarDays size={16} />
              执行方式
            </span>
            <p>{detail}</p>
          </>
        )}
      </div>
    </aside>
  );
}
