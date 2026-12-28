import { useState } from "react";

type ListProps = { title: string; items: string[] };

function Item({ label }: { label: string }) {
  return <li className="item">{label}</li>;
}

function EmptyList() {
  return <p>Nothing here</p>;
}

export function List({ title, items }: ListProps) {
  const [open, setOpen] = useState(true);
  if (items.length === 0) {
    return <EmptyList />;
  }
  return (
    <section>
      <h1>{title}</h1>
      <button onClick={() => setOpen(!open)}>Toggle</button>
      {open && <ul>{items.map((item) => <Item key={item} label={item} />)}</ul>}
    </section>
  );
}
