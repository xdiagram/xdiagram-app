import { prisma } from "./db";

export const byEmail = (email: string) => prisma.user.findUnique({ where: { email } });

export async function rename(id: number, nickname: string) {
  return this.prisma.user.update({ where: { id }, data: { nickname } });
}

export const latest = () => db.order.findMany({ orderBy: { createdAt: "desc" }, select: { total: true, status: true } });
