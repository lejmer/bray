# Learn Bray, part 5: Describe things with structs

Ada wants three sacks, and Bo wants twelve. So far, we've kept the name in one place and the number in another, and hoped that nobody mixes them up. With two customers, that works. With two hundred, Ada will get Bo's oats.

In this part, we'll put things together that belong together. Then we'll teach them what they can do, and we'll build a cart that can't be overloaded, no matter who loads it.

We'll keep the `deliveries` project and replace the code once more. From here on, the program will only grow.

## Put values together

Replace the contents of `src/main.bray` with:

```bray
module app;

using std.io;

struct Delivery
{
    customer: string;
    sacks: i32;
}

func main()
{
    let first: Delivery =
    {
        customer = "Ada",
        sacks = 3,
    };

    std.io.print_line(f"{first.customer} gets {first.sacks} sacks");
}
```

Run `bray run`. It prints:

```text
Ada gets 3 sacks
```

`struct` declares a new type. A `Delivery` has two **fields**, and each field has a name and a type. From now on, `Delivery` is a type like `i32` or `string`. You can use it for a value, a parameter, or a result.

To create one, list the fields and their values between braces. Bray knows from the type after the colon what you're creating. A dot gets you to a field.

If you know Python or JavaScript, this may look like a dictionary or an object with a few entries. The difference is that a struct always has exactly the fields that its type names. Leave out the line with `sacks = 3,` and run `bray check`:

```text
error E7329: no value is given for 'sacks'

at src/main.bray:14:5..16:5
   |
14 |     {
   |     ^
15 |         customer = "Ada",
   |         ^^^^^^^^^^^^^^^^^
16 |     };
   |     ^ this needs more values
   > note: 'sacks' has the type i32
```

There's no delivery without a number, and nobody finds out three functions later that the number is `undefined`. Put the line back.

## Change a field

Ada calls again. She always does. Create the delivery with `let mut`, and add a line below it:

```bray
let mut first: Delivery =
{
    customer = "Ada",
    sacks = 3,
};

first.sacks += 2;
```

Run `bray check`:

```text
error E7037: 'first.sacks' can't be changed here, because the code has no mutable access to it

at src/main.bray:19:5..19:15
   |
19 |     first.sacks += 2;
   |     ^^^^^^^^^^^ this needs mutable access
   > help: A field on the way to this place isn't declared with `mut`, so it keeps its value. Declare it as in `mut name: string;`, or make a new value of its type.
```

We've said that `first` can change, but that's only half of it. The struct has a say in this, too. Each field stays the way it was unless it's marked with `mut`. The help tells us that the field is the problem. Change the struct:

```bray
struct Delivery
{
    customer: string;
    mut sacks: i32;
}
```

Run `bray run`:

```text
Ada gets 5 sacks
```

So there are two locks, and you need both keys. The `mut` in the struct says which parts of a delivery can ever change. The `mut` after `let` says that this particular delivery can. We didn't mark `customer`. An order for Ada can grow, but it won't turn into an order for Bo. If somebody writes code that tries it, they'll hear about it.

## Give it something to do

What does a delivery weigh? We could write a function with a `Delivery` as its parameter, and that would be fine. But the weight is something that you'd ask the delivery, so let's put the function there. Add a constant above the struct and a function inside of it:

```bray
const SACK_WEIGHT: i32 = 25;

struct Delivery
{
    customer: string;
    mut sacks: i32;

    func weight() -> i32
    {
        return self.sacks * SACK_WEIGHT;
    }
}
```

Then add this to the end of `main`:

```bray
std.io.print_line(f"That's {first.weight()} kg");
```

Run `bray run`. The new line is:

```text
That's 125 kg
```

A function inside a type is a **method**. You call it with a dot after the value, and inside the method, `self` is that value. Here, `self` is `first`. In many languages, you can leave out `self` or `this` and write only `sacks`. In Bray, you can't, because whoever reads it should see that this isn't a local name.

If you know classes from other languages, a struct with methods does most of what a class does. What it doesn't have is inheritance. A delivery can't be a special kind of something else. When several types have something in common, we'll use traits, and those come in part 13.

### Let a method change something

Changing the number of sacks from the outside works, but a method can explain what's going on. Add this one below `weight`:

```bray
mut func add(pos more: i32)
{
    self.sacks += more;
}
```

And replace `first.sacks += 2;` in `main` with:

```bray
first.add(2);
```

Run `bray run`. The output is the same as before.

A method that changes its value has to say so. That's what the `mut` in front of `func` is for. Without it, Bray rejects the line with `self.sacks`. It's the third place where you can write `mut`, and it always means the same thing. Something can change here, and somebody has decided that it may.

Because of that, you can look at the list of methods and know which ones can change a delivery. `weight` can't. You don't have to read it to be sure.

## Fill in what's usual

Most customers order oats. It would be nice not to have to say so each time. A field can have a default, just like a parameter. Add a field to `Delivery`:

```bray
goods: string = "oats";
```

Put it below `customer`, and change the first `print_line` in `main` to use it:

```bray
std.io.print_line(f"{first.customer} gets {first.sacks} sacks of {first.goods}");
```

Then add a second delivery to the end of `main`:

```bray
let second: Delivery =
{
    customer = "Bo",
    goods = "hay",
    sacks = 4,
};

std.io.print_line(f"{second.customer} gets {second.sacks} sacks of {second.goods}");
```

Run `bray run`. It prints:

```text
Ada gets 5 sacks of oats
That's 125 kg
Bo gets 4 sacks of hay
```

Ada's delivery doesn't mention any goods, so it gets oats.

Use defaults for what really is the usual case, and not to get rid of an error. If there's no sensible default for the number of sacks, don't invent one. The donkey has carried enough test data.

## Build a cart that can't be overloaded

In part 3, a contract protected the function `load`. It worked because `load` was the only way to put sacks on the cart. Now that we have structs, the cart can have fields, and somebody could change them without asking `load`. So let's give the contract to the cart. Add this below `Delivery`:

```bray
const CART_SIZE: i32 = 10;

struct Cart
    requires(self.loaded <= CART_SIZE)
{
    mut loaded: i32 = 0;

    mut func load(pos sacks: i32)
    {
        self.loaded += sacks;
    }
}
```

`requires` on a struct is about every value of that type, all the time. No cart ever has more than ten sacks on it. Run `bray check`:

```text
error E7149: cannot establish type requirement `(self.loaded <= 10)`

at src/main.bray:33:9..33:28
   |
33 |         self.loaded += sacks;
   |         ^^^^^^^^^^^^^^^^^^^^ nothing proves the requirement of the type after this
   > help: establish the condition first, for example with a branch or an assertion, or require it in the enclosing declaration
```

Bray is right. `load` takes any number, and after the addition, there could be a hundred sacks on the cart. The struct has made a promise that the method doesn't keep. The method has to ask for a number that fits:

```bray
mut func load(pos sacks: i32)
    requires(sacks <= CART_SIZE - self.loaded)
    ensures(self.loaded == old.self.loaded + sacks)
{
    self.loaded += sacks;
}
```

The `requires` is the room that's left on the cart. The `ensures` tells the caller what has changed. `old.self.loaded` is the number from before the call. Without that line, nobody outside would know how full the cart is after loading it once.

Add this to the end of `main`:

```bray
let mut cart: Cart = {};

cart.load(4);
cart.load(5);

std.io.print_line(f"On the cart: {cart.loaded} sacks");
```

`{}` creates a cart in which every field has its default. Run `bray run`. The new line is:

```text
On the cart: 9 sacks
```

Now change `cart.load(5)` to `cart.load(7)` and run `bray check`:

```text
error E7149: cannot establish call requirement `(7 <= 10 - cart.loaded)`
```

Bray has kept count. It knows that four sacks are on the cart, so seven more are one too many. Even `cart.loaded = 50;` in the middle of `main` wouldn't get past it, because the promise belongs to the cart and not to one careful function. Change the number back to `5`.

In other languages, you'd hide the field, check the number in `load`, and throw an error if it's too large. That works, too. You find out while the program runs, and the one who finds out is usually a customer.

You won't need a contract on most of your structs. `Delivery` doesn't have one, and it's doing fine. But when you hear yourself say "this must always be true", you now know where to write it.

## Check the finished program

This is the whole program:

```bray
module app;

using std.io;

const SACK_WEIGHT: i32 = 25;

struct Delivery
{
    customer: string;
    goods: string = "oats";
    mut sacks: i32;

    func weight() -> i32
    {
        return self.sacks * SACK_WEIGHT;
    }

    mut func add(pos more: i32)
    {
        self.sacks += more;
    }
}

const CART_SIZE: i32 = 10;

struct Cart
    requires(self.loaded <= CART_SIZE)
{
    mut loaded: i32 = 0;

    mut func load(pos sacks: i32)
        requires(sacks <= CART_SIZE - self.loaded)
        ensures(self.loaded == old.self.loaded + sacks)
    {
        self.loaded += sacks;
    }
}

func main()
{
    let mut first: Delivery =
    {
        customer = "Ada",
        sacks = 3,
    };

    first.add(2);

    std.io.print_line(f"{first.customer} gets {first.sacks} sacks of {first.goods}");

    std.io.print_line(f"That's {first.weight()} kg");

    let second: Delivery =
    {
        customer = "Bo",
        goods = "hay",
        sacks = 4,
    };

    std.io.print_line(f"{second.customer} gets {second.sacks} sacks of {second.goods}");

    let mut cart: Cart = {};

    cart.load(4);
    cart.load(5);

    std.io.print_line(f"On the cart: {cart.loaded} sacks");
}
```

And this is what it prints:

```text
Ada gets 5 sacks of oats
That's 125 kg
Bo gets 4 sacks of hay
On the cart: 9 sacks
```

## Exercises

1. Give `Cart` a method `room` that returns how many more sacks fit. Use it to print `Room for 1 more`.
2. Add a struct `Donkey` with a name, an age, and the number of carrots that it has eaten today. Write a method that feeds it a carrot. Which fields should be `mut`?
3. Fill the cart to the top. Store the result of `cart.room()` in `free`, and call `cart.load(free)`. Why doesn't it compile, and what does `room` have to promise?

<details>
<summary>Solutions</summary>

**Exercise 1.** It only looks at the cart, so it needs no `mut`:

```bray
func room() -> i32
{
    return CART_SIZE - self.loaded;
}
```

```bray
std.io.print_line(f"Room for {cart.room()} more");
```

**Exercise 2.** The name stays the same, and the carrots change. The age is a matter of opinion. It does change, but not while this program runs:

```bray
struct Donkey
{
    name: string;
    age: i32;
    mut carrots: i32 = 0;

    mut func feed()
    {
        self.carrots += 1;
    }
}
```

**Exercise 3.** Callers only know what a function promises, and `room` promises nothing. It could return a million. With an `ensures`, Bray knows that the result fits:

```bray
func room() -> i32
    ensures(result == CART_SIZE - self.loaded)
{
    return CART_SIZE - self.loaded;
}
```

```bray
let free: i32 = cart.room();

cart.load(free);
```

</details>

## Next up

You can now build your own types, give them methods, and make them keep their promises.

One thing about our deliveries still bothers the donkey. The goods are a `string`, and a `string` can be anything, including `"otas"`. [Part 6: Choose between cases with unions](06-unions-and-patterns.md) gives the program a list of what we actually sell.
