import { useState } from "preact/hooks";
import { send } from "../api.js";
import "./Volume.css";

export const Volume = ({ volume, muted }) => {
  // Holds the dragged volume, so incoming updates don't move the thumb under a finger.
  const [dragged, setDragged] = useState(null);
  const muteLabel = muted ? "Unmute" : "Mute";

  const setVolume = async (event) => {
    setDragged(null);
    await send("PATCH", "/status", { volume: Number(event.target.value) });
  };

  return (
    <div class="Volume">
      <button
        title={muteLabel}
        aria-label={muteLabel}
        onClick={() => send("PATCH", "/status", { muted: !muted })}
      >
        {muteLabel}
      </button>
      <input
        class="Volume-slider"
        type="range"
        min="0"
        max="100"
        step="1"
        value={dragged ?? volume}
        title="Volume"
        aria-label="Volume"
        onInput={(event) => setDragged(event.target.value)}
        onChange={setVolume}
      />
    </div>
  );
};
