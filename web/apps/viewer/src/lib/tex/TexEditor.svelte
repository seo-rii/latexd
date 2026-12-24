<script lang="ts">
  import { onMount, untrack } from "svelte";
  import { defaultKeymap, history, historyKeymap } from "@codemirror/commands";
  import { HighlightStyle, StreamLanguage, bracketMatching, syntaxHighlighting } from "@codemirror/language";
  import { stex } from "@codemirror/legacy-modes/mode/stex";
  import { highlightSelectionMatches, searchKeymap } from "@codemirror/search";
  import { EditorState, RangeSet, StateEffect, StateField } from "@codemirror/state";
  import {
    Decoration, EditorView, GutterMarker, drawSelection, gutterLineClass, highlightActiveLine,
    highlightActiveLineGutter, highlightSpecialChars, keymap, lineNumbers
  } from "@codemirror/view";
  import { tags } from "@lezer/highlight";

  let { file, text, errorLines, onChange }: {
    file: string;
    /** The text of the file when it is opened. Later the editor knows it better. */
    text: string;
    errorLines: number[];
    onChange: (text: string) => void;
  } = $props();

  let host: HTMLDivElement;
  let view: EditorView | null = null;
  let opened = "";
  const states = new Map<string, EditorState>();

  const setErrors = StateEffect.define<number[]>();
  const errorLine = Decoration.line({ class: "cm-errorLine" });
  class ErrorGutter extends GutterMarker {
    elementClass = "cm-errorGutter";
  }
  const errorGutter = new ErrorGutter();
  const errors = StateField.define<{ lines: RangeSet<Decoration>; gutter: RangeSet<GutterMarker> }>({
    create: () => ({ lines: Decoration.none, gutter: RangeSet.empty }),
    update(value, transaction) {
      let next = { lines: value.lines.map(transaction.changes), gutter: value.gutter.map(transaction.changes) };
      for (const effect of transaction.effects) {
        if (effect.is(setErrors)) {
          const starts = Array.from(new Set(effect.value))
            .filter((line) => line >= 1 && line <= transaction.state.doc.lines)
            .sort((left, right) => left - right)
            .map((line) => transaction.state.doc.line(line).from);
          next = {
            lines: Decoration.set(starts.map((start) => errorLine.range(start))),
            gutter: RangeSet.of(starts.map((start) => errorGutter.range(start)))
          };
        }
      }
      return next;
    },
    provide: (field) => [
      EditorView.decorations.from(field, (value) => value.lines),
      gutterLineClass.from(field, (value) => value.gutter)
    ]
  });

  const colors = HighlightStyle.define([
    { tag: tags.comment, color: "#7a8194", fontStyle: "italic" },
    { tag: [tags.tagName, tags.keyword], color: "#0b6b67" },
    { tag: [tags.atom, tags.number, tags.string], color: "#9a4a00" },
    { tag: [tags.bracket, tags.special(tags.variableName)], color: "#57607a" }
  ]);

  const extensions = [
    lineNumbers(), highlightActiveLine(), highlightActiveLineGutter(), highlightSpecialChars(), history(),
    drawSelection(), bracketMatching(), highlightSelectionMatches(), EditorView.lineWrapping,
    StreamLanguage.define(stex), syntaxHighlighting(colors), errors,
    keymap.of([...defaultKeymap, ...historyKeymap, ...searchKeymap]),
    EditorView.contentAttributes.of({
      "aria-label": "LaTeX source", spellcheck: "false", autocapitalize: "off", autocorrect: "off"
    }),
    EditorView.updateListener.of((update) => {
      if (update.docChanged) {
        onChange(update.state.doc.toString());
      }
    })
  ];

  function open() {
    if (!view || opened === file) {
      return;
    }
    if (opened) {
      states.set(opened, view.state);
    }
    opened = file;
    const known = states.get(file);
    view.setState(known?.doc.toString() === text ? known : EditorState.create({ doc: text, extensions }));
  }

  /** The line of the caret, counted from one. */
  export function caretLine() {
    return view ? view.state.doc.lineAt(view.state.selection.main.head).number : 1;
  }

  export function select(line: number) {
    if (!view) {
      return;
    }
    const { from, to } = view.state.doc.line(Math.max(1, Math.min(line, view.state.doc.lines)));
    view.dispatch({
      selection: { anchor: from, head: to },
      effects: EditorView.scrollIntoView(from, { y: "center" })
    });
    view.focus();
  }

  /** Forgets all files, for a project with other files of the same names. */
  export function reset() {
    states.clear();
    opened = "";
    open();
  }

  onMount(() => {
    view = new EditorView({ parent: host });
    open();
    return () => view?.destroy();
  });

  $effect(() => {
    void file;
    untrack(open);
  });

  $effect(() => {
    void file;
    view?.dispatch({ effects: setErrors.of(errorLines) });
  });
</script>

<div class="editor" bind:this={host}></div>

<style>
  .editor {
    min-height: 0;
    height: 100%;
    overflow: hidden;
  }

  .editor :global(.cm-editor) {
    height: 100%;
    background: #fff;
    color: #1f2433;
    font-size: 0.875rem;
  }

  .editor :global(.cm-editor.cm-focused) {
    outline: none;
  }

  .editor :global(.cm-scroller) {
    font-family: ui-monospace, "SFMono-Regular", "Cascadia Code", Menlo, Consolas, monospace;
    line-height: 1.6;
  }

  .editor :global(.cm-gutters) {
    border-right: 1px solid #e3e6ee;
    background: #f7f8fb;
    color: #8a91a5;
  }

  .editor :global(.cm-activeLine),
  .editor :global(.cm-activeLineGutter) {
    background: rgba(13, 124, 120, 0.07);
  }

  .editor :global(.cm-errorLine) {
    background: rgba(200, 48, 48, 0.1);
  }

  .editor :global(.cm-errorGutter) {
    background: #c83030;
    color: #fff;
  }

  /* Smaller text makes phones zoom into the page when the editor gets the focus. */
  @media (pointer: coarse) {
    .editor :global(.cm-editor) {
      font-size: 1rem;
    }
  }
</style>
