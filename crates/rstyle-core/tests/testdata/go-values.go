package main

import (
	"math"
	"unsafe"
)

func appendFresh() int {
	a := [3]int{1, 2, 3}
	s := a[:2:2]
	t := append(s, 9)
	t[0] = 7
	return 10*a[0] + a[2]
}

func appendReuse() int {
	a := [3]int{1, 2, 3}
	s := a[:2:3]
	t := append(s, 9)
	t[0] = 7
	return 10*a[0] + a[2]
}

func parallel() int {
	x, y, z := 1, 3, 5
	x, y, z = z, x, y
	return 100*x + 10*y + z
}

func compound() int {
	q := make(chan int, 2)
	q <- 0
	q <- 1
	a := [2]int{3, 4}
	a[<-q] += 2 * 3
	return 100*len(q) + 10*a[0] + a[1]
}

func channelEnd() int {
	q := make(chan int, 2)
	q <- 3
	close(q)
	x := <-q
	y, ok := <-q
	if ok {
		return -1
	}
	return 10*x + y
}

func sparse() int {
	a := [5]int{1: 4, 3: 8}
	return a[0] + 10*a[1] + a[3]
}

func freshPointer() int {
	x := 1
	p := new(x)
	x = 5
	return 10*(*p) + x
}

func convertedPointer() int {
	type A struct{ X int }
	type B struct{ X int }
	a := A{3}
	p := (*B)(&a)
	p.X = 7
	return a.X
}

func convertedSlice() int {
	type A []int
	type B []int
	a := A{3, 5}
	b := B(a)
	b[0] = 7
	return 10*a[0] + a[1]
}

func copiedArray() int {
	a := []int{6, 8}
	b := [2]int(a)
	a[0] = 9
	return 10*b[0] + a[0]
}

func arrayPointer() int {
	a := [4]int{2, 3, 5, 8}
	x := unsafe.Slice(&a[1], 2)
	y := (*[2]int)(unsafe.Pointer(&a[1]))[:]
	x[0] = 6
	y[1] = 9
	return 1000*(len(x)+cap(y)) + 100*y[0] + 10*x[1] + a[1]
}

func nilView() bool {
	p := (*int)(nil)
	s := unsafe.Slice(p, 0)
	return s == nil
}

func nilLookup() int {
	var m map[int]int
	clear(m)
	return m[4]
}

func replacedEntry() int {
	a := map[int]int{1: 3, 2: 4}
	b := a
	b[1] = 7
	delete(b, 2)
	x, ok := a[2]
	if ok {
		return -1
	}
	return 10*a[1] + x
}

func stringBytes() int {
	b := []byte("hé")
	s := string(b)
	b[0] = '!'
	return len(s) + int(s[0])
}

func stringRunes() int {
	rs := []rune("\xffλ")
	return len(string(rs)) + int(rs[0])
}

func invalidRune() int {
	n := int32(-1)
	return len(string(n))
}

func bitArithmetic() int {
	x := uint8(7)
	y := uint8(3)
	return int((x &^ y) | (y << 4) ^ (x & y))
}

func signedDivision() int {
	x, y := int8(-128), int8(-1)
	q, r := x/y, x%y
	return int(q) + int(r)
}

func roundedSum() int {
	x := float32(16777216)
	k := float32(1)
	z := float32(x + k)
	return int(z - x)
}

func complexParts() int {
	x := float64(9007199254740992)
	v := complex(x, x)
	d := complex(float64(1), float64(2))
	z := complex128(v + d)
	return 10*int(real(z)-x) + int(imag(z)-x)
}

func negativeZero() bool {
	a := math.Copysign(0, -1)
	b := math.Copysign(0, 1)
	return math.Signbit(min(a, b))
}

func infinity() bool {
	a := math.Inf(-1)
	b := float64(5)
	return min(a, b) == a
}

func mismatchedTypes() bool {
	var x any = int8(5)
	var y any = int16(5)
	return x == y
}

func unsupportedIndex(index int) int {
	a := []int{3, 7}
	return a[index]
}

func invalidStore() int {
	s := []int{2, 5}
	s[2] = 7
	return s[0]
}

func failedConversion() int {
	s := []int{2, 5}
	a := [3]int(s)
	return a[0]
}

func closedSend() int {
	q := make(chan int, 1)
	close(q)
	q <- 1
	return len(q)
}

func tupleDiscard() int {
	x, y := 3, 7
	_, x = x, y
	return x
}

func arrayCast() int {
	type Row [2]int
	type Table [2]int
	x := Row{4, 5}
	y := Table(x)
	y[0] = 7
	return 10*x[0] + y[0]
}

func recordCast() int {
	type Row struct{ X int }
	type Table struct{ X int }
	x := Row{X: 4}
	y := Table(x)
	y.X = 7
	return 10*x.X + y.X
}

func nilChannelSize() int {
	var q chan int
	return 10*len(q) + cap(q)
}

func bufferedSize() int {
	q := make(chan int, 4)
	q <- 2
	return 10*len(q) + cap(q)
}

func channelCount() int {
	q := make(chan int, 2)
	q <- 3
	q <- 5
	close(q)
	n := 0
	for range q {
		n++
	}
	return n
}

func closureStore() int {
	x := 3
	f := func() int { x++; return x }
	v := f()
	return 10*x + v
}

func nilInterfaces() bool {
	var x any
	var y any
	return x == y
}

func boxedRight() bool {
	x := byte(2)
	var y any = uint8(2)
	return x == y
}

func boxedComplex() bool {
	var x any = complex64(2 + 3i)
	var y any = complex64(2 + 3i)
	return x == y
}

func boxedFloat() bool {
	var x any = float32(4)
	var y any = float32(4)
	return x == y
}

func boxedBool() bool {
	var x any = true
	var y any = true
	return x == y
}

func boxedText() bool {
	var x any = "abc"
	var y any = "abd"
	return x == y
}

func boxedRune() bool {
	var x any = rune('a')
	var y any = int32(97)
	return x == y
}

func channelsEqual() bool {
	x := make(chan int)
	y := make(chan int)
	return x == y
}

func arraysEqual() bool {
	x := [2]int{1, 2}
	y := [2]int{1, 2}
	return x == y
}

func recordsEqual() bool {
	type R struct {
		X int
		Y bool
	}
	x := R{1, true}
	y := R{1, true}
	return x == y
}

func recordsUnequal() bool {
	type R struct {
		X int
		Y bool
	}
	x := R{1, true}
	y := R{2, true}
	return x == y
}

func localPointers() bool {
	x, y := 1, 2
	return &x == &y
}

func cellPointers() bool {
	x := [2]int{1, 2}
	return &x[0] == &x[1]
}

func scalarCompare() bool {
	a, b := float32(1), float32(2)
	return a < b && a <= b && b > a && b >= a
}

func singleOps() int {
	x, y := float32(4), float32(2)
	return int((+x - y) * x / y)
}

func signedFloat() int {
	n := 3
	x := float32(n)
	return int(-x)
}

func complexProduct() int {
	x := complex64(2 + 3i)
	y := complex64(3 + 1i)
	z := -x * y
	return int(real(z)*10 + imag(z))
}

func complexDivision() int {
	x := complex64(4 + 8i)
	y := complex64(2i)
	z := x / y
	return int(real(z)*10 + imag(z))
}

func complexCompare() bool {
	x := complex64(2 + 3i)
	y := complex128(x)
	return y == complex128(2+3i)
}

func complexFraction() int {
	x := complex128(1.5 + 2.5i)
	return int(real(x) + imag(x))
}

func positiveInfinity() bool {
	return math.Inf(1) > 1
}

func unicodeRunes() int {
	text := "A€😀"
	runes := []rune(text)
	return int(runes[2]) + len(runes)
}

func nonLiteralBool() bool {
	type B bool
	x := true
	return bool(B(x))
}

func dynamicAssertion() int {
	var x any = 4
	return x.(int)
}

func implicitInteger() int {
	a := int(7)
	v := float64(a)
	return int(v)
}

func simpleLoop() int {
	sum := 0
	for n := 0; n < 4; n++ {
		sum += n
	}
	return sum
}

func evaluateSubscript() int {
	q := make(chan int, 1)
	q <- 1
	a := [2][3]int{}
	return 10*len(a[<-q]) + len(q)
}

func noTail() bool {
	return noMore(pairValues())
}

func concreteRecord() int {
	type R struct{ X, Y int }
	x := R{Y: 8}
	return x.X + x.Y
}

func pointerLiteral() int {
	type R struct{ X int }
	a := [1]*R{{3}}
	return a[0].X
}

func channelControl() int {
	var q chan int
	if q == nil {
		q = make(chan int, 1)
	}
	q <- 3
	close(q)
	return <-q
}

func boxedReverse() bool {
	var x any = 2
	var y any
	return x == y
}

func impossibleWidth() bool {
	var n any = uint8(2)
	_, ok := n.(uint16)
	return ok
}

func assertedInterface() bool {
	var x any = 4
	_, ok := x.(any)
	return ok
}

func noMethod() bool {
	var x any = 4
	_, ok := x.(interface{ Get() int })
	return ok
}

func countSigned() bool {
	var x any = 3
	n, ok := x.(int)
	return ok && n == 3
}

func renameByte() int {
	s := []byte("Go")
	type B []byte
	b := B(s)
	return int(b[1])
}

func unboxedNumber() int {
	x := 4
	y := any(x)
	return y.(int)
}

func arrayPassed() int {
	x := [2]int{1, 2}
	return rowValue(x)
}

func nilPassed() bool {
	var p *int
	return noPointer(p)
}

func assignedWildcard() int {
	s := []int{7}
	_ = s[0]
	return len(s)
}

func convertedPointerIdentity() int {
	type P *int
	x := 3
	ptr := P(&x)
	*ptr = 8
	return x
}

func declaredInLoop() int {
	n := 0
	for i := 1; i <= 3; i++ {
		k := 2 * i
		n += k
	}
	return n
}

func exactZeroTerms() int {
	x, z := float64(4), float64(0)
	return int((z + x) + (x + z))
}

func emptyInterface() bool {
	var x any
	var y any = x
	return y == nil
}

func explicitComplex() int {
	x := complex(2, 3)
	return int(real(x) + imag(x))
}

func integerComplex() int {
	x := complex128(2)
	y := complex128(1.0)
	return int(real(x + y))
}

func boxedChannel() bool {
	q := make(chan int)
	var x any = q
	var y any = q
	return x == y
}

func nilAssertion() bool {
	var x any
	_, ok := x.(int)
	return ok
}

func dynamicComplex() int {
	f := float32(3)
	z := complex(f, 2)
	return int(real(z)*10 + imag(z))
}

func untypedParts() int {
	x := complex(2.0, 3.0)
	return int(real(x) + imag(x))
}

func pointerRead() int {
	n := 4
	return read(&n)
}

func scalarArgument() int {
	n := 2
	f := func(x int) int { return x + n }
	return f(4)
}

func copyMap() int {
	m := map[int]int{1: 4}
	_ = peek(m)
	return m[1]
}

func mutateMap() int {
	m := map[int]int{1: 4}
	v := setEntry(m)
	return 10*v + m[1]
}

func arrayWindow() int {
	a := []int{2, 3, 4}
	p := (*[2]int)(a)
	p[0] = 7
	return 10*a[0] + p[1]
}

func floatCast() int {
	x := float64(4.5)
	return int(x)
}

func aliasToSelf() bool {
	type A struct{ X int }
	x := A{4}
	var y any = x
	_, ok := y.(A)
	return ok
}

func staticMethod() int {
	v := meter(3)
	return v.plus(4)
}

func largeUntyped() int {
	x := complex(9007199254740993.0, 2.0)
	return int(real(x))
}

func invalidClose() int {
	q := make(chan int)
	close(q)
	close(q)
	return 3
}

func blockedReceive() int {
	q := make(chan int, 1)
	return <-q
}

func nilMapWrite() int {
	var m map[int]int
	m[1] = 2
	return m[1]
}

func invalidAssertion() int {
	var x any = 4
	return int(x.(int8))
}

func overflowChannel() int {
	q := make(chan int, 257)
	return len(q)
}

func unknownLoop(n int) int {
	sum := 0
	for i := 0; i < n; i++ {
		sum++
	}
	return sum
}

func unfencedSum() int {
	a, b := float32(16777216), float32(1)
	x := a + b
	return int(x - a)
}

func largeRuneSequence() int {
	s := "0123456789"
	t := s + s + s + s + s + s + s + s + s + s
	x := []rune(t + t + t)
	return len(x)
}

func pairValues() (int, int) { return 2, 3 }

func noMore(x, y int, xs ...int) bool {
	return xs == nil
}

func loopWithCall() int {
	x := 0
	for i := 0; i < 2; i++ {
		x += len("a")
	}
	return x
}

func largeByteSequence() int {
	s := "0123456789"
	t := s + s + s + s + s + s + s + s + s + s
	x := []byte(t + t + t)
	return len(x)
}

func mixedAliases() int {
	x := 3
	a := []int{2}
	return readPair(&x, a)
}

func readPair(a *int, b []int) int { return *a + b[0] }

func escapedClosure() int {
	s := []int{3}
	f := func() int { return s[0] }
	return f()
}

func untransferable() int {
	a := []int{2}
	return read(&a[0])
}

func read(x *int) int {
	return *x
}

func unsupportedClosure() int {
	x := []int{3}
	f := func(s []int) int { return s[0] }
	return f(x)
}

func escapedEnvironment() int {
	g := nonScalarClosure()
	return g()
}

func nonScalarClosure() func() int {
	x := []int{1}
	return func() int {
		return x[0]
	}
}

func divideByZero() int {
	n := 0
	return 2 / n
}

func nonFinite() int {
	x := math.Inf(1)
	return int(x)
}

func unknownFloat() int {
	x := 1.0
	y := 1e100
	return int((x + y) - y)
}

func invalidShift() int {
	n := -1
	return 1 << n
}

func pointerOnNil() int {
	var p *int
	return *p
}

func beforeOverflow() int {
	x := math.Inf(1)
	y := x + x
	return int(y)
}

func unknownDivision() int {
	x, y := float32(7), float32(0)
	return int(x / y)
}

func unverifiedPointer() bool {
	x, y := new(int), new(int)
	return x == y
}

func rowValue(x [2]int) int {
	return x[1]
}

func noPointer(p *int) bool {
	return p == nil
}

func blockedSend() int {
	var q chan int
	q <- 0
	return 1
}

func closeNil() int {
	var c chan int
	close(c)
	return 1
}

type meter int

func (m meter) plus(n int) int {
	return int(m) + n
}

func nilReceiver() int {
	var p *meter
	return p.plus(3)
}

func peek(m map[int]int) int {
	return m[1]
}

func setEntry(m map[int]int) int {
	m[1] = 2
	return m[1]
}

func unorderedMap() int {
	m := map[int]int{1: 4}
	return m[1] + setEntry(m)
}

func nonLocalEnvironment() int {
	g := passClosure()
	return g()
}

func passClosure() func() int {
	return localClosure()
}

func nilInvoke() int {
	var f func() int
	return f()
}

func directResult() int {
	return localClosure()()
}

func nilRead() int {
	var q chan int
	return <-q
}

func recordParameter() int {
	x := point{3}
	return readPoint(&x)
}

type point struct{ X int }

func readPoint(x *point) int {
	return x.X
}

func returnedRecord() int {
	x := sendPoint()
	return x.X
}

func sendPoint() point { return point{3} }

func stackLimit() int {
	return descend(100)
}

func descend(n int) int {
	if n == 0 {
		return 1
	}
	return descend(n - 1)
}

func nestedConversion() int {
	type A int
	type B int
	x := A(3)
	y := (*B)(&x)
	return int(*y)
}

func nestedInterface() bool {
	var x any = wrapper[int]{3}
	_, ok := x.(wrapper[int8])
	return ok
}

type wrapper[T any] struct{ X T }

func nonPrimitiveParam() int {
	x := point{2}
	return x.echo([1]int{2})
}

func (x point) echo(n [1]int) int {
	return x.X + n[0]
}

func localClosure() func() int {
	x := 5
	return func() int {
		return x
	}
}

func main() {
	println(appendFresh(), appendReuse(), parallel(), compound(), channelEnd(), sparse(), freshPointer())
	println(convertedPointer(), convertedSlice(), copiedArray(), arrayPointer(), nilView(), nilLookup(), replacedEntry())
	println(stringBytes(), stringRunes(), invalidRune(), bitArithmetic(), signedDivision(), roundedSum(), complexParts())
	println(negativeZero(), infinity(), mismatchedTypes())
	println(tupleDiscard(), arrayCast(), recordCast(), nilChannelSize(), bufferedSize(), channelCount())
	println(closureStore(), nilInterfaces(), boxedRight(), boxedComplex(), boxedFloat(), boxedBool())
	println(boxedText(), boxedRune(), channelsEqual(), arraysEqual(), recordsEqual(), recordsUnequal())
	println(localPointers(), cellPointers(), scalarCompare(), singleOps(), signedFloat(), complexProduct())
	println(complexDivision(), complexCompare(), complexFraction(), positiveInfinity(), unicodeRunes(), nonLiteralBool())
	println(dynamicAssertion(), implicitInteger(), simpleLoop(), evaluateSubscript(), noTail(), concreteRecord())
	println(pointerLiteral(), channelControl(), boxedReverse(), impossibleWidth(), assertedInterface(), noMethod())
	println(countSigned(), renameByte(), unboxedNumber(), arrayPassed(), nilPassed(), assignedWildcard())
	println(convertedPointerIdentity(), declaredInLoop(), exactZeroTerms(), emptyInterface(), explicitComplex(), integerComplex())
	println(boxedChannel(), nilAssertion(), dynamicComplex(), untypedParts(), pointerRead(), scalarArgument())
	println(copyMap(), mutateMap(), arrayWindow(), floatCast(), aliasToSelf(), staticMethod())
	println(largeUntyped())
}
