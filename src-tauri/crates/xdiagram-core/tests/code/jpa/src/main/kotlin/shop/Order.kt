package shop

@Entity
@Table(name = "orders")
class Order(
    @Id val id: Long,
    @ManyToOne @JoinColumn(name = "user_id") val user: User,
    val total: BigDecimal,
    var status: String,
)
