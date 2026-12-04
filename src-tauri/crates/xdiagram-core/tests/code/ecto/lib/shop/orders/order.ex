defmodule Shop.Orders.Order do
  use Ecto.Schema

  schema "orders" do
    belongs_to :user, Shop.Accounts.User
    field :total, :decimal
    field :status, :string
  end
end
