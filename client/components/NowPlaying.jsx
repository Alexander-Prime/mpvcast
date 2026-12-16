import { useState } from "preact/hooks";
import { send } from "../api.js";
import "./NowPlaying.css";

const clock = (seconds) => {
  const whole = Math.floor(seconds);
  const minutes = Math.floor(whole / 60);
  return `${minutes}:${String(whole % 60).padStart(2, "0")}`;
};

export const NowPlaying = ({ playback }) => {
  // Holds the dragged position, so incoming updates don't move the thumb under a finger.
  const [dragged, setDragged] = useState(null);
  const position = playback?.position ?? 0;
  const duration = playback?.duration ?? 0;

  const seek = async (event) => {
    setDragged(null);
    await send("PUT", "/playback/position", {
      seconds: Number(event.target.value),
    });
  };

  return (
    <div class="NowPlaying">
      <p class="NowPlaying-title">
        {playback
          ? (playback.current.title ?? playback.current.url)
          : "Nothing playing"}
      </p>
      <input
        class="NowPlaying-scrubber"
        type="range"
        min="0"
        max={duration}
        step="1"
        value={dragged ?? position}
        disabled={!duration}
        onInput={(event) => setDragged(event.target.value)}
        onChange={seek}
      />
      <p class="NowPlaying-clock">
        {duration ? `${clock(position)} / ${clock(duration)}` : ""}
      </p>
    </div>
  );
};
