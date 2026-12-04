defmodule Shop.Orders.OrderItem do
  use Ecto.Schema

  @primary_key false
  schema "order_items" do
    belongs_to :order, Shop.Orders.Order
    field :sku, :string
    field :quantity, :integer, source: :qty
  end
end
