import { lazy, Suspense, useLayoutEffect, useMemo } from "react";
import styles from "./Board.module.css";
import Column from "./Column.jsx";
import Toolbar from "./Toolbar.jsx";
import { statuses } from "./data.js";
import filterCards from "./filterCards.js";
import { useBoard } from "./store.jsx";

const Details = lazy(() => import("./Details.jsx"));

export default function Board() {
  const { cards, query, priority, compact, selectedId } = useBoard();
  const visible = useMemo(() => filterCards(cards, query, priority), [cards, query, priority]);
  const selected = cards.find((card) => card.id === selectedId);

  useLayoutEffect(() => {
    performance.mark("ready");
  }, []);

  return (
    <div className={compact ? `${styles.board} compact` : styles.board}>
      <Toolbar visibleCount={visible.length} />
      <div className={styles.content}>
        <div className={styles.columns}>
          {statuses.map((status) => (
            <Column
              key={status.id}
              name={status.name}
              cards={visible.filter((card) => card.status === status.id)}
            />
          ))}
        </div>
        {selected && (
          <Suspense fallback={<p role="status">Loading details…</p>}>
            <Details card={selected} />
          </Suspense>
        )}
      </div>
    </div>
  );
}
