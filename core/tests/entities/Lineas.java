package demo;
import javax.persistence.*;

@Entity
@Table(name = "LINEAS")
public class Lineas implements java.io.Serializable {
    @EmbeddedId
    @AttributeOverrides({
        @AttributeOverride(name = "pedidoId", column = @Column(name = "PEDIDO_ID", nullable = false)),
        @AttributeOverride(name = "numero", column = @Column(name = "NUMERO", nullable = false)) })
    public LineasId getId() { return null; }

    @ManyToOne(fetch = FetchType.LAZY)
    @JoinColumn(name = "PEDIDO_ID", nullable = false, insertable = false, updatable = false)
    public Pedidos getPedidos() { return null; }

    @Column(name = "IMPORTE")
    public java.math.BigDecimal getImporte() { return null; }
}
