import { createRoot } from "react-dom/client";
import Board from "./Board.jsx";
import { BoardProvider } from "./store.jsx";

createRoot(document.getElementById("root")).render(
  <BoardProvider>
    <Board />
  </BoardProvider>,
);
