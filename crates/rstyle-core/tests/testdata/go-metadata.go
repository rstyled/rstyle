package main

import (
	"reflect"
	"unsafe"
)

type L struct {
	X int `json:"x"`
}
type R struct {
	X int `json:"x"`
}

func same() bool     { return reflect.TypeFor[L]() == reflect.TypeFor[L]() }
func distinct() bool { return reflect.TypeFor[L]() != reflect.TypeFor[R]() }
func tags() bool {
	return reflect.TypeFor[struct {
		X int `json:"id"`
	}]() != reflect.TypeFor[struct {
		X int `json:"x"`
	}]()
}
func missing() string   { return reflect.TypeFor[L]().Field(0).Tag.Get("db") }
func fieldName() string { return reflect.TypeFor[L]().Field(0).Tag.Get("json") }
func plain() string {
	return reflect.TypeFor[struct {
		X int
		Y int `json:"y"`
	}]().Field(0).Tag.Get("json")
}
func raw() bool  { a := [2]byte{97, 98}; return unsafe.String(&a[0], 2) == "ab" }
func empty() int { var p *byte; return len(unsafe.String(p, 0)) }
func address() int {
	a := [2]uint32{4, 8}
	p := unsafe.Pointer(&a[1])
	return int(*(*uint32)(unsafe.Add(p, 0)))
}
func floatAddress() int {
	a := [2]float32{1, 5}
	p := unsafe.Pointer(&a[0])
	return int(*(*float32)(unsafe.Add(p, 4)))
}
func distance() int {
	var a struct {
		X byte
		Y uint32
	}
	return int(uintptr(unsafe.Pointer(&a.Y)) - uintptr(unsafe.Pointer(&a)))
}
func addition() bool {
	var a struct {
		X byte
		Y uint32
	}
	return 4+uintptr(unsafe.Pointer(&a)) == uintptr(unsafe.Pointer(&a.Y))
}
func nilValues() int {
	var a []int = nil
	var b map[int]int = nil
	var c func() = nil
	var d chan int = nil
	var e unsafe.Pointer = nil
	_ = c
	_ = e
	return len(a) + len(b) + len(d)
}
func sliceNil() int   { var s []int; s = nil; return len(s) }
func channelNil() int { var c chan int; c = nil; return len(c) }
func nilRaw() bool    { var p unsafe.Pointer; p = nil; return p == nil }
func nilFunc() bool   { var f func(); f = nil; return f == nil }
func addressArray() int {
	a := [2]byte{2, 3}
	return int(uintptr(unsafe.Pointer(&a[1])) - uintptr(unsafe.Pointer(&a[0])))
}
func offsetSlice() int {
	a := [4]uint32{1, 2, 3, 4}
	s := a[1:3]
	return int(uintptr(unsafe.Pointer(&s[1])) - uintptr(unsafe.Pointer(&a[0])))
}
func otherBuffer() int {
	a := [2]uint32{1, 2}
	b := a
	return int(uintptr(unsafe.Pointer(&a[1])) - uintptr(unsafe.Pointer(&b[1])))
}
func liveRaw() bool    { n := 3; p := unsafe.Pointer(&n); return nil != p }
func keyString() int   { s := "\xff\x80"; return int(s[0])*1000 + int(s[1]) }
func untouched() bool  { n := 0; return false && (1/n == 0) }
func guaranteed() bool { n := 0; return true || (1/n == 0) }
func repeated() int    { n := make(chan int, 2); n <- 5; n <- 6; <-n; return <-n }
func byValue() int     { p := &[2]int{3, 5}; q := *p; *p = [2]int{8, 9}; return q[0]*10 + p[1] }
func literal() int     { p := &L{X: 6}; return p.X }
func nilAssign() bool  { var m map[int]int; m = nil; return m == nil }
func badIndex() string { return reflect.TypeFor[L]().Field(2).Tag.Get("json") }
func unrelated() int {
	var a, b uint32
	return int(uintptr(unsafe.Pointer(&a)) - uintptr(unsafe.Pointer(&b)))
}
func main() {
	println(same(), distinct(), tags(), missing(), fieldName(), plain())
	println(raw(), empty(), address(), floatAddress(), distance(), addition())
	println(sliceNil(), channelNil(), nilRaw(), nilFunc(), addressArray(), offsetSlice(), liveRaw(), keyString())
	println(nilValues(), untouched(), guaranteed(), repeated(), byValue(), literal(), nilAssign())
}
