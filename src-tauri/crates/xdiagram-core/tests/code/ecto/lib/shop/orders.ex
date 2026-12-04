defmodule Shop.Orders do
  import Ecto.Query
  alias Shop.Repo
  alias Shop.Accounts.User
  alias Shop.Orders.{Order, OrderItem}

  def customer(email), do: Repo.get_by(User, email: email)

  def paid_totals do
    from(o in Order, where: o.status == "paid", select: o.total)
    |> Repo.all()
  end

  def for_user(id) do
    Order
    |> where([o], o.user_id == ^id)
    |> Repo.all()
  end

  def ship(id) do
    from(o in Order, where: o.id == ^id)
    |> Repo.update_all(set: [status: "shipped"])
  end

  def add_item(sku, q) do
    %OrderItem{sku: sku, quantity: q}
    |> Repo.insert()
  end

  def clear(id), do: Repo.query!("DELETE FROM order_items WHERE order_id = $1", [id])

  def emails, do: Repo.all(from(u in "users", select: u.email))
end
