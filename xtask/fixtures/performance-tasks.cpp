#if BRAY_WORKLOAD == 32 || BRAY_WORKLOAD == 33
#include <coroutine>
#include <cstdlib>
#include <deque>
#include <utility>

namespace
{

// One queue of ready tasks that the calling thread serves in order.
std::deque<std::coroutine_handle<>> ready;

template <typename Value> class Task
{
  public:
    struct promise_type
    {
        Value value{};
        std::coroutine_handle<> waiter;

        Task get_return_object()
        {
            return Task{std::coroutine_handle<promise_type>::from_promise(*this)};
        }

        std::suspend_always initial_suspend() const noexcept
        {
            ready.push_back(std::coroutine_handle<promise_type>::from_promise(const_cast<promise_type&>(*this)));

            return {};
        }

        std::suspend_always final_suspend() const noexcept
        {
            if (waiter)
                ready.push_back(waiter);

            return {};
        }

        void return_value(Value result) noexcept
        {
            value = result;
        }

        void unhandled_exception() const noexcept
        {
            std::abort();
        }
    };

    explicit Task(std::coroutine_handle<promise_type> handle) : handle_(handle)
    {
    }

    Task(Task const&) = delete;
    Task& operator=(Task const&) = delete;

    ~Task()
    {
        handle_.destroy();
    }

    bool await_ready() const noexcept
    {
        return handle_.done();
    }

    void await_suspend(std::coroutine_handle<> waiter) const noexcept
    {
        handle_.promise().waiter = waiter;
    }

    Value await_resume() const noexcept
    {
        return handle_.promise().value;
    }

  private:
    std::coroutine_handle<promise_type> handle_;
};

// Runs the task and every task that it starts.
template <typename Value> Value run(Task<Value> const& root)
{
    while (!ready.empty())
    {
        const auto next = ready.front();

        ready.pop_front();
        next.resume();
    }

    if (!root.await_ready())
        std::abort();

    return root.await_resume();
}

#if BRAY_WORKLOAD == 32
struct Yield
{
    bool await_ready() const noexcept
    {
        return false;
    }

    void await_suspend(std::coroutine_handle<> task) const
    {
        ready.push_back(task);
    }

    void await_resume() const noexcept
    {
    }
};

Task<std::size_t> take_turns(std::size_t count)
{
    std::size_t turns = 0;

    while (turns < count)
    {
        co_await Yield{};
        ++turns;
    }

    co_return turns;
}

Task<std::size_t> count_turns()
{
    const auto first = take_turns(8192);
    const auto second = take_turns(8192);
    const std::size_t turns = co_await first;

    co_return turns + co_await second;
}

bool workload()
{
    return run(count_turns()) == 16384;
}
#else
Task<std::uint64_t> next_value(std::uint64_t value)
{
    const std::uint64_t first = value ^ (value << 13);
    const std::uint64_t second = first ^ (first >> 7);

    co_return second ^ (second << 17);
}

Task<std::uint64_t> compute()
{
    std::uint64_t value = 88172645463325252;

    for (std::size_t index = 0; index < 1024; ++index)
        value = co_await next_value(value);

    co_return value;
}

bool workload()
{
    return run(compute()) == 4723409133481682248U;
}
#endif

}
#endif
