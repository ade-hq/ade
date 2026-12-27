package main

import (
	"fmt"
	"os"
	"strconv"

	uv "github.com/charmbracelet/ultraviolet"
)

func main() {
	cols, err := strconv.Atoi(os.Args[1])
	if err != nil {
		panic(err)
	}
	rows, err := strconv.Atoi(os.Args[2])
	if err != nil {
		panic(err)
	}
	renderer := uv.NewTerminalRenderer(os.Stdout, []string{"TERM=xterm-256color", "COLORTERM=truecolor"})
	renderer.SetTabStops(cols)
	renderer.SetBackspace(true)
	renderer.SetFullscreen(false)
	renderer.SetRelativeCursor(true)
	renderer.Resize(cols, rows)

	// Stream more than one screen of linked output, then paint the visible table.
	renderer.WriteString("\x1b[?5W")
	for row := 0; row < rows+7; row++ {
		renderer.WriteString(fmt.Sprintf("\x1b]8;;https://example.org/stream/%d\x1b\\stream row %02d\x1b]8;;\x1b\\\r\n", row, row))
	}
	renderer.WriteString("\x1b[H")
	renderer.SetPosition(0, 0)

	buf := uv.NewRenderBuffer(cols, rows)
	label := "linked cell"
	for row := 0; row < rows-1; row++ {
		for col := 0; col < cols; col += 24 {
			put(buf, col, row, label, fmt.Sprintf("https://example.org/table/%d/%d", row, col))
		}
	}
	put(buf, 0, rows-1, "status: initial table", "")
	renderer.Render(buf)
	flush(renderer)

	// Start at the right edge and edit cells from right to left. The renderer
	// picks each relative move itself, with hard tabs and backspace available.
	row := rows / 2
	for col := ((cols - 4) / 8) * 8; col > 8; col -= 24 {
		renderer.MoveTo(min(col+5, cols-1), row)
		renderer.MoveTo(col, row)
		put(buf, col, row, "edit", fmt.Sprintf("https://example.org/edit/%d", col))
		renderer.Render(buf)
		flush(renderer)
	}
	put(buf, 0, rows-1, "status: updated table", "")
	renderer.Render(buf)
	flush(renderer)
}

func put(buf *uv.RenderBuffer, col, row int, text, url string) {
	for offset, ch := range text {
		if col+offset >= buf.Width() {
			break
		}
		buf.SetCell(col+offset, row, &uv.Cell{
			Content: string(ch),
			Width:   1,
			Link:    uv.Link{URL: url},
		})
	}
}

func flush(renderer *uv.TerminalRenderer) {
	if err := renderer.Flush(); err != nil {
		panic(err)
	}
}
