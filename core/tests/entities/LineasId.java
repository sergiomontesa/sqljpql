package demo;
import javax.persistence.*;

@Embeddable
public class LineasId implements java.io.Serializable {
    @Column(name = "PEDIDO_ID", nullable = false)
    public long getPedidoId() { return 0; }

    @Column(name = "NUMERO", nullable = false)
    public int getNumero() { return 0; }

    public boolean equals(Object other) { return false; }
    public int hashCode() { return 0; }
}
