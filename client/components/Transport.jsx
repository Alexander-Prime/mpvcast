import { send } from "../api.js";
import { TransportButton } from "./TransportButton.jsx";
import "./Transport.css";

const skip = (delta) => send("PATCH", "/playback/position", { delta });

export const Transport = ({ paused }) => (
  <div class="Transport">
    <TransportButton
      class="Transport-button"
      label="Previous"
      icon="previous"
      onClick={() => send("POST", "/playback/previous")}
    />
    <TransportButton
      class="Transport-button"
      label="Back 10 seconds"
      title="Back 10s"
      icon="back"
      onClick={() => skip(-10)}
    />
    <TransportButton
      class="Transport-button"
      label={paused ? "Play" : "Pause"}
      icon={paused ? "play" : "pause"}
      onClick={() => send("POST", paused ? "/playback/play" : "/playback/pause")}
    />
    <TransportButton
      class="Transport-button"
      label="Forward 10 seconds"
      title="Forward 10s"
      icon="forward"
      onClick={() => skip(10)}
    />
    <TransportButton
      class="Transport-button"
      label="Next"
      icon="next"
      onClick={() => send("POST", "/playback/next")}
    />
  </div>
);
