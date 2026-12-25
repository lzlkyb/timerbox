interface Props {
  label: string;
  options: [string, string, (number | undefined)?][];
  value: string;
  onChange: (value: string) => void;
}

export default function AdminSwitch({ label, options, value, onChange }: Props) {
  return (
    <div className="admin-switch" role="group" aria-label={label}>
      {options.map(([id, title, count]) => (
        <button key={id} type="button" aria-pressed={value === id} onClick={() => onChange(id)}>
          {title}{count != null && <small>{count}</small>}
        </button>
      ))}
    </div>
  );
}
