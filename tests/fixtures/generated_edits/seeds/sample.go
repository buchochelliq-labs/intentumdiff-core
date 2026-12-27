//go:build linux && amd64

// Package queue holds waiting jobs.
package queue

import (
	"errors"
	"fmt"
)

const limit = 10

var errFull = errors.New("queue is full")

// Job is one unit of work.
type Job struct {
	ID   int    `json:"id"`
	Name string `json:"name,omitempty"`
}

type Queue struct {
	jobs   []Job
	closed bool
}

func (q *Queue) Add(job Job) error {
	if q.closed || len(q.jobs) >= limit {
		return errFull
	}
	q.jobs = append(q.jobs, job)
	return nil
}

func (q *Queue) Drain(out chan<- string) int {
	defer close(out)
	sent := 0
	for i, job := range q.jobs {
		if job.ID == 0 {
			continue
		}
		if i > 5 && job.Name != "" {
			break
		}
		go func(name string) { fmt.Println(name) }(job.Name)
		out <- fmt.Sprintf("%d: %s", job.ID, job.Name)
		sent += 1
	}
	q.closed = true
	return sent
}
