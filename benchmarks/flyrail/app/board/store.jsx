import { createContext, useContext, useReducer } from "react";
import { cards } from "./data.js";

const StateContext = createContext(null);
const DispatchContext = createContext(null);

const initialState = { cards, query: "", priority: "all", compact: false, selectedId: null };

function reducer(state, action) {
  switch (action.type) {
    case "search":
      return { ...state, query: action.query };
    case "filter":
      return { ...state, priority: action.priority };
    case "toggleCompact":
      return { ...state, compact: !state.compact };
    case "select":
      return { ...state, selectedId: action.id };
    case "move":
      return {
        ...state,
        cards: state.cards.map((card) =>
          card.id === action.id ? { ...card, status: action.status } : card,
        ),
      };
    default:
      throw new Error(`Unknown action: ${action.type}`);
  }
}

export function BoardProvider({ children }) {
  const [state, dispatch] = useReducer(reducer, initialState);

  return (
    <DispatchContext.Provider value={dispatch}>
      <StateContext.Provider value={state}>{children}</StateContext.Provider>
    </DispatchContext.Provider>
  );
}

export const useBoard = () => useContext(StateContext);
export const useDispatch = () => useContext(DispatchContext);
