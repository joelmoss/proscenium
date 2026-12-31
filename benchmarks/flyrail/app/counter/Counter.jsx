import { useLayoutEffect, useState } from "react";
import styles from "./Counter.module.css";

export default function Counter() {
  const [count, setCount] = useState(0);
  const [step, setStep] = useState(1);

  useLayoutEffect(() => {
    performance.mark("ready");
  }, []);

  return (
    <section className={styles.counter}>
      <h1>Counter</h1>
      <output className={styles.value} aria-label="Count">
        {count}
      </output>
      <div className={styles.actions}>
        <button type="button" onClick={() => setCount((value) => value - step)}>
          Decrease
        </button>
        <button type="button" onClick={() => setCount((value) => value + step)}>
          Increase
        </button>
        <button type="button" onClick={() => setCount(0)} disabled={count === 0}>
          Reset
        </button>
      </div>
      <label>
        Step{" "}
        <select value={step} onChange={(event) => setStep(Number(event.target.value))}>
          <option>1</option>
          <option>5</option>
          <option>10</option>
        </select>
      </label>
    </section>
  );
}
