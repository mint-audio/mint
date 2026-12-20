import { VoiceReducer } from "./voice-reducer";

// The audio thread has its own globals, which the DOM types leave out.
declare const sampleRate: number;
declare function registerProcessor(name: string, processor: unknown): void;
declare class AudioWorkletProcessor { readonly port: MessagePort; }

registerProcessor("mint-voice", class extends AudioWorkletProcessor {
  static parameterDescriptors = [{ name: "voice", defaultValue: 1, minValue: 0, maxValue: 1, automationRate: "k-rate" }];
  private reducer = new VoiceReducer(sampleRate);

  process([input]: Float32Array[][], [output]: Float32Array[][], { voice }: Record<string, Float32Array>) {
    const left = output![0]!, right = output![1]!, level = voice![0]!;
    const fromLeft = input![0], fromRight = input![1] ?? fromLeft;
    for (let i = 0; i < left.length; i++) {
      this.reducer.push(fromLeft?.[i] ?? 0, fromRight?.[i] ?? 0, level);
      left[i] = this.reducer.left; right[i] = this.reducer.right;
    }
    return true;
  }
});
