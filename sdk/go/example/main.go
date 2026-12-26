// Backs up a folder into a new repository, then prints what is in it.
package main

import (
	"context"
	"fmt"
	"log"
	"os"
	"time"

	"github.com/efe-clk/apeiron/sdk/go"
)

func main() {
	if len(os.Args) != 3 {
		log.Fatal("usage: example <new repository> <folder>")
	}
	if err := run(os.Args[1], os.Args[2]); err != nil {
		log.Fatal(err)
	}
}

func run(path, folder string) error {
	repo, err := apeiron.Init(path)
	if err != nil {
		return err
	}
	defer repo.Close()

	job, err := repo.Backup(apeiron.BackupOptions{Source: folder, Ref: "main"})
	if err != nil {
		return err
	}
	defer job.Close()
	done, err := job.Watch(context.Background(), 200*time.Millisecond, func(p apeiron.Progress) {
		fmt.Println(p.Phase, p.ItemsDone)
	})
	if err != nil {
		return err
	}
	fmt.Println("snapshot", done.Snapshot)

	entries, err := repo.List(apeiron.ListRequest{Snapshot: "main"})
	for _, entry := range entries {
		fmt.Println(entry.Kind, entry.Name)
	}
	return err
}
