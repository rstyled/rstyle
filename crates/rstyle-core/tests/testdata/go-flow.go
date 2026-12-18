package main

var mirror = initialized
var initialized = seed()
var empty int
var total = mirror + initialized

func init() { empty = total - 8 }

func seed() int { return 4 }

func buffered() (int, int) {
	c := make(chan int, 2)
	c <- 7
	c <- 11
	first := <-c
	return first, <-c
}

func mixed(in chan int) int {
	c := make(chan int, 1)
	d := make(chan int, 1)
	in <- 1
	d <- 2
	c <- 3
	two(d)
	return <-c
}
func emptyQueue() {
	c := make(chan int, 1)
	<-c
	c <- 4
}

func blocked() int {
	var c chan int
	return <-c
}

func drained() (int, bool) {
	c := make(chan int)
	close(c)
	v, ok := <-c
	return v, ok
}

func observed(c chan int) (int, int) { return len(c), cap(c) }

func sendClosed() {
	c := make(chan int, 1)
	close(c)
	defer settle()
	c <- 7
}

func rendezvous() {
	c := make(chan int)
	go func() { <-c }()
	c <- 7
	go func() { c <- 11 }()
	<-c
}

func shared() int {
	c := make(chan int, 1)
	c <- 7
	v, _ := two(c)
	return v
}

func ready() int {
	select {
	case make(chan int, 1) <- 7:
		return 1
	default:
		return 0
	}
}

func unavailable() int {
	select {
	case make(chan int) <- 7:
		return 1
	case <-make(chan int, 2):
		return 2
	default:
		return 3
	}
}

func two(c chan int) (int, bool) {
	select {
	case v, ok := <-c:
		return v, ok
	}
}

func one(c chan int) int {
	var x int
	select {
	case x = <-c:
		return x
	}
}

func silence() {
	var c chan int
	select {
	case <-c:
	}
}

func inner()       { defer println("inner"); panic(7) }
func settle()      { recover() }
func ordered()     { defer println("older"); defer settle(); inner() }
func outside() any { return recover() }
func nilPanic()    { defer func() { recover() }(); panic(nil) }
func delayed() (n int) {
	n = 2
	defer func(v int) { n += v }(n)
	n = 4
	return n + 1
}

func zeros() (n int, s string, p *int) { return }
func zeroArray() (v [2]int)            { return }
func zeroChannel() (c chan int)        { return }
func forward() (a int, b int)          { return buffered() }

type List []int

func compare[T comparable](a, b T) bool { return a == b }
func genericFault() bool                { return compare[any]([]int{1}, []int{2}) }
func eqInt[T any](x, y int) bool        { return x == y }
func fixed() bool                       { return eqInt[any](4, 5) }
func genericSafe() bool                 { return compare[any](7, 7) }
func byValue(x any) bool                { return compare[any](x, x) }
func boxed() bool                       { return compare[any](any(1), any(3)) }
func known() bool                       { return compare[int](1, 3) }
func arrayEq() bool                     { return compare[any]([1]int{7}, [1]int{7}) }
func mapEq() bool                       { return compare[any](map[int]int{}, map[int]int{}) }
func distinct() bool                    { return compare[any](List{1}, []int{1}) }
func different() bool                   { return [2]any{5, []int{1}} == [2]any{7, []int{2}} }
func same() bool                        { return [2]any{5, []int{1}} == [2]any{5, []int{2}} }

type pair struct{ X, Y any }

func record() bool { return (pair{Y: any([]int{1}), X: any(5)}) != (pair{Y: any([]int{2}), X: any(7)}) }

func choose[T any](x any) int {
	switch v := x.(type) {
	case T:
		return 1
	case []T, []byte:
		return 2
	case [2]rune, *T:
		return 3
	case List:
		return 5
	case nil:
		return 4
	case interface{ Read() }:
		v.Read()
		return 6
	case string:
		return 7
	default:
		return 0
	}
}

func seq(yield func(int) bool) {
	if !yield(2) {
		return
	}
	yield(5)
}
func broken(yield func(int) bool)     { yield(2); yield(5) }
func pairs(yield func(int, int) bool) { yield(2, 5) }
func collect() {
	for x, y := range pairs {
		print(x, y)
	}
	for range seq {
		break
	}
}

func full() int {
	n := 0
	for v := range seq {
		n += v
	}
	return n
}
func stop() int {
	for v := range broken {
		return v
	}
	return -1
}
func counted() []func() int {
	var fs []func() int
	for i := 0; i < 6; i++ {
		fs = append(fs, func() int { return i })
		i++
	}
	return fs
}
func conditional(skip bool) int {
	n := 0
	for i := 0; i < 3; i++ {
		if skip {
			continue
		}
		n += i
	}
	return n
}
func ranged() []*int {
	var pointers []*int
	for _, v := range []int{2, 5} {
		pointers = append(pointers, &v)
	}
	return pointers
}
func reused() []*int {
	var pointers []*int
	var v int
	for _, v = range []int{2, 5} {
		pointers = append(pointers, &v)
	}
	return pointers
}

func ranges(in <-chan int16) {
	for i, v := range [2]int{7, 4} {
		println(i, v)
	}
	for i, v := range &[2]int{7, 4} {
		println(i, v)
	}
	for i := range []int{7, 4} {
		println(i)
	}
	for i, v := range "é\xffZ" {
		println(i, int(v))
	}
	for i := range 4 {
		println(i)
	}
	for i := range 0 {
		println(i)
	}
	for k, v := range map[string]int{"a": 7, "b": 4} {
		println(k, v)
	}
	for k := range map[int]int(nil) {
		println(k)
	}
	for v := range in {
		println(v)
	}
}
func sparse() {
	for i, v := range [3]int{1} {
		println(i, v)
	}
	for i := range []int(nil) {
		println(i)
	}
	for i, v := range "€🍀" {
		println(i, v)
	}
}

func updates() {
	m := map[int]int{1: 11, 2: 22}
	other := map[int]int{}
	for k := range m {
		k = k + 1
		delete(other, k)
		println(k)
		delete(m, k)
		m[3] = 3
	}
}

func keep(x, y int) int   { return x }
func read(p *pair) bool   { return (*p).X == seed() }
func variable() int       { x := 1; touch := func() int { x = 7; return 0 }; return keep(x, touch()) }
func guarded(x bool) bool { return x && seed() > 0 }
func stores() int         { k := 4; m := map[int]int{k: 1, k: 7}; return m[k] }

func main() {
	if empty != 0 {
		go inner()
		panic("main")
	}
	ordered()
	nilPanic()
	println(mirror, ready(), unavailable(), outside() == nil, delayed(), full(), choose[int]([]int{}))
}

type Wrapper[T any] struct{ Value T }

func classify[T any](x any) bool {
	var local = x
	switch local.(type) {
	case bool:
		return true
	case T:
		return true
	case int:
		return false
	default:
		return false
	}
}
func choices(x any) bool {
	return classify[string](x) || classify[Wrapper[int]](x) || classify[map[int]int](x)
}

func strides(yield func(int) bool) {
	for i := 0; i < 6; i++ {
		if i%2 == 0 {
			continue
		}
		if !yield(i) {
			return
		}
	}
}
func stride() (n int) {
	for v := range strides {
		func() { n += v }()
	}
	return
}

func partial(src []int) {
	for range src {
	}
	for range map[string]int{"\xff": 1} {
	}
	for range map[int]string{1: "\xfe"} {
	}
}

func guardedPanic() { defer settle(); panic("handled") }
func startGuarded() { go guardedPanic() }

// Each argument read and the call itself count toward the 48-operation limit.
func orderLimit(x int) {
	// 47 reads
	println(
		x, x, x, x, x, x, x, x, x, x, x, x,
		x, x, x, x, x, x, x, x, x, x, x, x,
		x, x, x, x, x, x, x, x, x, x, x, x,
		x, x, x, x, x, x, x, x, x, x, x,
	)
	// 48 reads
	println(
		x, x, x, x, x, x, x, x, x, x, x, x,
		x, x, x, x, x, x, x, x, x, x, x, x,
		x, x, x, x, x, x, x, x, x, x, x, x,
		x, x, x, x, x, x, x, x, x, x, x, x,
	)
	// 49 reads
	println(
		x, x, x, x, x, x, x, x, x, x, x, x,
		x, x, x, x, x, x, x, x, x, x, x, x,
		x, x, x, x, x, x, x, x, x, x, x, x,
		x, x, x, x, x, x, x, x, x, x, x, x,
		x,
	)
}
