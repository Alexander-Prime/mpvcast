import { useServerState } from "../useServerState.js";
import { AddLink } from "./AddLink.jsx";
import { NowPlaying } from "./NowPlaying.jsx";
import { Transport } from "./Transport.jsx";
import { Volume } from "./Volume.jsx";
import { Quality } from "./Quality.jsx";
import { Errors } from "./Errors.jsx";
import { Queue } from "./Queue.jsx";
import "./App.css";

const IDLE = {
  status: {
    playback: null,
    volume: 100,
    muted: false,
    max_height: null,
    errors: [],
  },
  queue: [],
};

export const App = () => {
  const { status, queue } = useServerState() ?? IDLE;
  const playback = status.playback;

  return (
    <main class="App">
      <h1>mpvcast</h1>
      <AddLink />
      <NowPlaying playback={playback} />
      <Transport paused={!playback || playback.paused} />
      <Volume volume={status.volume} muted={status.muted} />
      <Quality maxHeight={status.max_height} />
      <Errors errors={status.errors} />
      <Queue tracks={queue} currentIndex={playback?.current_index} />
    </main>
  );
};
